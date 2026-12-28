// SPDX-License-Identifier: Apache-2.0
//! A Zigbee network that runs: the stick, the network it keeps, and the
//! devices in it.
//!
//! [`Mesh::start`] begins with what is in the data folder and goes on until
//! [`Mesh::stop`]. A stick that is not there, or is pulled out, is looked for
//! again and again; when it is back, so is the same network. What happens is
//! told to everybody who has [subscribed](Mesh::subscribe).
//!
//! The hub is the coordinator and trust centre of a centralised network
//! (Zigbee R23, 4.6; Base Device Behavior 3.0.1, chapter 6).

mod abilities;
mod device;
mod file;
mod interview;
mod run;
mod talk;
mod zdo;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use thiserror::Error;
use tokio::sync::{Notify, Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

pub use crate::ezsp::port::Port;
#[cfg(feature = "home")]
pub(crate) use abilities::{
    CLIMATE, COOL_TO, COVER, HEAT_TO, LIFT, LOCAL_TEMPERATURE, LOCK, LOCK_STATE, RUNNING_STATE,
    SYSTEM_MODE, TILT,
};
pub use device::{Colour, Covering, Device, DoorLock, Endpoint, Kind, Stage, Thermostat, Zone};
pub use file::{DEVICES_FILE, Eui64, NETWORK_FILE, NoAddress};

use crate::ezsp::ncp::{Incoming, Ncp, NcpError};
use crate::pairing::InstallCode;
use crate::zcl::data_type::AttributeValue;
use file::Folder;
use talk::Urgency;

/// The endpoint of the hub, and the profile of its messages: Home Automation,
/// which every Zigbee 3.0 device has (Base Device Behavior 3.0.1, 6.1).
const HUB_ENDPOINT: u8 = 1;
const HOME_AUTOMATION: u16 = 0x0104;

/// How many messages may be on their way at the same time, by what they are
/// for. One to a device without power, or that sleeps, can take half a minute to
/// fail, and nobody who switches a lamp is to wait for that. Together they are as
/// many as the stick is told to have room for.
struct Lanes {
    /// What somebody wants of a device that is there.
    orders: Semaphore,
    /// The same, of one that has not been heard.
    orders_to_silent: Semaphore,
    /// To find out what a device is and what it has made of a command.
    questions: Semaphore,
    /// To find out whether a device is there.
    looks: Semaphore,
    sleepers: Semaphore,
}

impl Default for Lanes {
    fn default() -> Self {
        Self {
            orders: Semaphore::new(10),
            orders_to_silent: Semaphore::new(4),
            questions: Semaphore::new(6),
            looks: Semaphore::new(4),
            sleepers: Semaphore::new(8),
        }
    }
}

/// What a network needs to know before it starts.
#[derive(Clone, Debug)]
pub struct MeshConfig {
    /// Where the stick is.
    pub port: Port,
    /// The data folder.
    pub data_dir: PathBuf,
    pub timing: Timing,
}

impl MeshConfig {
    /// The usual settings.
    #[must_use]
    pub fn new(port: Port, data_dir: impl Into<PathBuf>) -> Self {
        Self {
            port,
            data_dir: data_dir.into(),
            timing: Timing::default(),
        }
    }
}

/// How long things take. The numbers are ours, except where it says otherwise.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timing {
    /// How long a device that is awake may take for an answer.
    pub answer: Duration,
    /// How long a message for a sleeping device waits for it to wake up.
    pub sleeper_patience: Duration,
    /// How long nothing has to be heard of a device with mains power before it
    /// is asked whether it is there.
    pub silence: Duration,
    /// How long nothing has to be heard of a sleeping device before it is
    /// taken for gone. It cannot be asked. Its battery is reported at least
    /// every twelve hours.
    pub sleeper_silence: Duration,
    /// How often that is looked at.
    pub look: Duration,
    /// The pause before a stick that is not there is looked for again. It
    /// doubles each time, up to `retry_most`.
    pub retry: Duration,
    pub retry_most: Duration,
    /// How often a device is asked what it can do. Somebody may have changed that
    /// at the device.
    pub learn: Duration,
    /// How long after an order a lock is asked where it is, one time after the
    /// other.
    pub lock_looks: [Duration; 4],
    /// How long nothing has to be heard of a lock that does not report before it
    /// is asked, and how long it may take to answer that.
    pub lock_silence: Duration,
    /// How long after a command a device is asked what it has made of it.
    pub settle: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(10),
            sleeper_patience: Duration::from_secs(26 * 3600),
            silence: Duration::from_secs(15 * 60),
            sleeper_silence: Duration::from_secs(25 * 3600),
            look: Duration::from_secs(60),
            retry: Duration::from_secs(1),
            retry_most: Duration::from_secs(30),
            learn: Duration::from_secs(24 * 3600),
            lock_looks: [2, 5, 10, 20].map(Duration::from_secs),
            lock_silence: Duration::from_secs(5 * 60),
            settle: Duration::from_millis(1500),
        }
    }
}

/// What can go wrong, in sentences for the person at the hub (Charter §6.3).
#[derive(Debug, Error)]
pub enum MeshError {
    #[error(
        "the Zigbee stick at `{port}` cannot be reached ({reason}) — check that it is plugged in \
         and that no other program uses it"
    )]
    NoStick { port: Port, reason: io::Error },
    /// The reason is for the log.
    #[error("the Zigbee stick does not work — unplug it, plug it in again and wait a minute")]
    Stick(#[source] NcpError),
    #[error(
        "the software on the Zigbee stick does not fit this hub — install the version that its \
         maker recommends"
    )]
    StickSoftware,
    #[error(
        "the Zigbee stick already belongs to another Zigbee network — use another stick, or start a \
         new network with `cave-home zigbee new-network`: the devices of the other one then have \
         to be added again"
    )]
    OtherNetwork,
    #[error(
        "this is not the Zigbee stick your devices know — plug the earlier one in, or start a new \
         network with `cave-home zigbee new-network` and add your devices again"
    )]
    OtherStick,
    #[error(
        "`{}` cannot be read ({reason}) — make the file readable for cave-home",
        path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },
    #[error("`{}` is damaged — put a saved copy of it back", path.display())]
    Damaged { path: PathBuf },
    #[error(
        "`{}` cannot be saved ({reason}) — {}",
        path.display(),
        to_save(reason)
    )]
    NotSaved { path: PathBuf, reason: io::Error },
    /// The computer has no random numbers to give.
    #[error("this computer cannot make a safe key for the Zigbee network ({0})")]
    NoKey(String),
    #[error(
        "`{}` is missing, and without it your Zigbee devices cannot be reached — put a saved copy \
         of it back, or start a new network with `cave-home zigbee new-network` and add your \
         devices again",
        path.display()
    )]
    NetworkFileMissing { path: PathBuf },
    /// See [`Mesh::begin_anew`].
    #[error("your Zigbee network needs no new beginning — nothing has been changed")]
    NothingToReplace,
    #[error("the Zigbee stick is not ready — wait a minute and try again")]
    NotReady,
    #[error("adding devices is possible for 1 to 254 seconds at a time")]
    Duration,
    #[error("the code of the device is not right — compare it with the label and enter it again")]
    Code,
    #[error(
        "the software on the Zigbee stick is too old for codes — add the device without its code, \
         or update the stick"
    )]
    CodeNotPossible,
    #[error("there is no such device in the Zigbee network")]
    NoDevice,
    #[error("the device does not answer — check that it has power, and try again")]
    NoAnswer,
    /// The device has the question and says nothing to it.
    #[error("the device has not told what it was asked — try again later")]
    NoReply,
    #[error("the device cannot do that")]
    Refused,
}

/// What a person does about a file that cannot be saved.
fn to_save(reason: &io::Error) -> &'static str {
    match reason.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "make room on the disk",
        _ => "make the data folder writable for cave-home",
    }
}

/// Why messages to the stick fail, as a [`MeshError`].
impl From<NcpError> for MeshError {
    fn from(error: NcpError) -> Self {
        match error {
            NcpError::TooOld(_) | NcpError::TooNew(_) => Self::StickSoftware,
            error => Self::Stick(error),
        }
    }
}

/// How the network is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MeshStatus {
    /// The stick is being started.
    Starting,
    Running {
        /// The protocol version of the stick.
        protocol: u8,
        channel: u8,
    },
    /// The stick is not there or does not work, for this reason, and is tried
    /// again.
    Waiting(String),
    Stopped,
}

/// What happens in the network.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MeshEvent {
    /// A device has joined, for the first time or once more. What it is, it tells
    /// later.
    Joined(Eui64),
    /// A device has told what it is, for the first time or anew.
    Device(Device),
    /// Whether a device can be reached.
    Available { address: Eui64, available: bool },
    /// A device is not in the network any more, because somebody has
    /// [removed](Mesh::remove) it.
    Removed(Eui64),
    /// A new network is being formed. No device is in it; those of the one
    /// before can be added again.
    NewNetwork,
    /// A device has told a value of one of its attributes.
    Value {
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        attribute: u16,
        value: AttributeValue,
    },
    /// A device has asked for something, as a button does.
    Command {
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        command: u8,
        payload: Vec<u8>,
    },
}

/// The running network. A clone is the same network.
#[derive(Clone)]
pub struct Mesh {
    inner: Arc<Inner>,
}

/// What the clones of a [`Mesh`] and its tasks share.
struct Inner {
    config: MeshConfig,
    folder: Folder,
    state: Mutex<State>,
    /// The stick, while it works.
    ncp: watch::Sender<Option<Ncp>>,
    status: watch::Sender<MeshStatus>,
    stopped: watch::Sender<bool>,
    /// Answers that are waited for.
    questions: Mutex<HashMap<Question, oneshot::Sender<Vec<u8>>>>,
    /// Messages of which the stick has not said yet whether they arrived.
    sent: Mutex<HashMap<u16, oneshot::Sender<bool>>>,
    sequence: AtomicU8,
    tag: AtomicU16,
    /// Whether the network does not start because that would lose another one,
    /// and whether somebody has agreed to it. Neither is remembered.
    is_in_the_way: AtomicBool,
    is_agreed: AtomicBool,
    /// Told when the stick is to be tried again at once.
    hurry: Notify,
    /// Held by whoever tells the stick to let devices join, or not to.
    door: tokio::sync::Mutex<()>,
    lanes: Lanes,
    /// Held by whoever writes to the data folder.
    disk: Arc<tokio::sync::Mutex<()>>,
    /// Told when a device has changed that is to be saved.
    changed: Notify,
    tasks: Mutex<JoinSet<()>>,
}

/// What an answer is recognised by.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Question {
    /// To a device, about itself (ZDO).
    Zdo { short: u16, sequence: u8 },
    /// To a cluster of a device.
    Zcl {
        address: Eui64,
        cluster: u16,
        sequence: u8,
    },
}

#[derive(Default)]
struct State {
    /// The address of the stick, once it has told it.
    hub: Option<Eui64>,
    devices: HashMap<Eui64, Known>,
    /// The devices that are known not to be in the network any more. See
    /// [`file::Devices::gone`].
    gone: BTreeMap<Eui64, Option<u64>>,
    /// Which device has which short address at the moment.
    shorts: HashMap<u16, Eui64>,
    /// When devices were removed. For a while they are not listened to.
    removed: HashMap<Eui64, Instant>,
    /// Messages of devices whose long address is being asked for.
    strangers: HashMap<u16, VecDeque<Incoming>>,
    listeners: Vec<mpsc::UnboundedSender<MeshEvent>>,
    /// The number of the time new devices may join, while they may.
    open: Option<u64>,
    opened: u64,
}

struct Known {
    device: Device,
    available: bool,
    /// When it was heard last, since the start. `None` as well while a message
    /// to it is under way or was lost: then it is to be looked for.
    heard: Option<Instant>,
    /// Since when it is known, in this run of the hub.
    since: Instant,
    /// Told when it says something: a sleeping device can be reached then.
    awake: Arc<Notify>,
    /// Held by everything that waits for it to take a message or to answer.
    wanted: Arc<()>,
    /// Whether somebody is asking it what it is.
    interviewed: bool,
    /// How often it has joined as if for the first time. What it was told
    /// before that, it does not know any more.
    joins: u32,
    /// Whether somebody is asking it for its values.
    refresh: Refresh,
    /// When it was asked last what it can do, `None` if not since the start.
    learned: Option<Instant>,
    looks: Looks,
    /// Held by whoever has a command for one of its endpoints: one at a time,
    /// so that none overtakes another.
    turns: HashMap<u8, Arc<tokio::sync::Mutex<()>>>,
    /// How many commands each of its endpoints was given.
    commands: HashMap<u8, u64>,
    /// The command it has sent last: a repeat has the same number.
    last_command: Option<(u16, u8, Instant)>,
}

/// Whether a device is being asked for its values.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Refresh {
    Over,
    Runs,
    /// Something has happened since it began, so it is asked once more.
    Again,
}

/// The questions to a silent device whether it is there.
#[derive(Default)]
struct Looks {
    /// Whether one is open.
    open: bool,
    /// How many there were since it was heard.
    count: u32,
    /// Not before then the next one.
    next: Option<Instant>,
}

/// The longest time between two of them. A device that has power again says so
/// itself.
const SELDOM: Duration = Duration::from_secs(15 * 60);

impl Looks {
    /// How long it is until the next one: `look`, and twice as long each time.
    fn pause(&self, look: Duration) -> Duration {
        look.saturating_mul(1 << self.count.min(16)).min(SELDOM)
    }
}

impl Known {
    fn new(device: Device) -> Self {
        Self {
            device,
            available: false,
            heard: None,
            since: Instant::now(),
            awake: Arc::default(),
            wanted: Arc::default(),
            interviewed: false,
            joins: 0,
            refresh: Refresh::Over,
            learned: None,
            looks: Looks::default(),
            turns: HashMap::new(),
            commands: HashMap::new(),
            last_command: None,
        }
    }

    const fn is_ready(&self) -> bool {
        self.device.is_described()
    }
}

/// The beginning of 2026, in seconds since 1970. A clock that says less has not
/// been set.
const SET: u64 = 1_767_225_600;

/// The time, in seconds since 1970.
fn seconds() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

impl State {
    /// A new network begins, and none of the devices is in it.
    fn begin_anew(&mut self) {
        self.shorts.clear();
        let now = seconds();
        for (address, known) in std::mem::take(&mut self.devices) {
            if known.is_ready() {
                self.gone.insert(address, Some(now));
            }
        }
        self.tell(&MeshEvent::NewNetwork);
    }

    /// Have the month of a lost device begin now, if it had begun by a clock that
    /// was not set, and that is set by now.
    fn count_from_now(&mut self) {
        let now = seconds();
        for since in self.gone.values_mut().flatten() {
            if *since < SET && now >= SET {
                *since = now;
            }
        }
    }

    /// Forget those that have joined and never said what they are: after a day,
    /// and the oldest if there are too many. Nobody has seen them, and one that
    /// says something later is a new one.
    fn forget_silent(&mut self, now: Instant) {
        const DAY: Duration = Duration::from_secs(24 * 3600);
        const MOST: usize = 100;
        let new = self.devices.iter().filter(|(_, known)| !known.is_ready());
        let mut new: Vec<_> = new
            .map(|(address, known)| (known.since, *address))
            .collect();
        new.sort_unstable();
        let too_many = new.len().saturating_sub(MOST);
        for (place, (since, address)) in new.into_iter().enumerate() {
            if place < too_many || now.saturating_duration_since(since) >= DAY {
                self.devices.remove(&address);
                self.shorts.retain(|_, known| *known != address);
            }
        }
    }

    fn tell(&mut self, event: &MeshEvent) {
        self.listeners
            .retain(|listener| listener.send(event.clone()).is_ok());
    }

    /// Say whether the device can be reached, if that is news.
    fn set_available(&mut self, address: Eui64, available: bool) {
        let Some(known) = self.devices.get_mut(&address) else {
            return;
        };
        if known.available != available && known.is_ready() {
            known.available = available;
            self.tell(&MeshEvent::Available { address, available });
        }
    }
}

impl Mesh {
    /// Start the network of the data folder of `config`, or a new one if there
    /// is none. It is there once its [status](Self::status) says so.
    ///
    /// To be called in a tokio runtime, on which it then runs until it is
    /// [stopped](Self::stop), also if nobody holds it any more.
    ///
    /// # Errors
    /// What is in the data folder cannot be read. It has not been changed.
    pub fn start(config: MeshConfig) -> Result<Self, MeshError> {
        let folder = Folder::new(config.data_dir.clone());
        // Read again when the stick is there. It is better to hear now that
        // that will not work.
        folder.network()?;
        let mut state = State::default();
        let kept = folder.devices()?;
        state.gone = kept.gone;
        state.count_from_now();
        for mut device in kept.devices {
            if device.stage == Stage::Configured
                && device.endpoints.iter().any(Endpoint::is_to_be_asked)
            {
                // It has been set up before anybody asked for that.
                device.stage = Stage::Described;
            }
            state.shorts.insert(device.short, device.address);
            state.devices.insert(device.address, Known::new(device));
        }
        let inner = Arc::new(Inner {
            config,
            folder,
            state: Mutex::new(state),
            ncp: watch::Sender::new(None),
            status: watch::Sender::new(MeshStatus::Starting),
            stopped: watch::Sender::new(false),
            questions: Mutex::default(),
            sent: Mutex::default(),
            sequence: AtomicU8::new(0),
            tag: AtomicU16::new(0),
            is_in_the_way: AtomicBool::new(false),
            is_agreed: AtomicBool::new(false),
            hurry: Notify::new(),
            door: tokio::sync::Mutex::default(),
            lanes: Lanes::default(),
            disk: Arc::default(),
            changed: Notify::new(),
            tasks: Mutex::default(),
        });
        let (running, saving) = (inner.clone(), inner.clone());
        let mut tasks = inner.tasks.lock();
        tasks.spawn(async move { running.run().await });
        tasks.spawn(async move { saving.save().await });
        drop(tasks);
        Ok(Self { inner })
    }

    /// Stop the network, and wait until what has changed last is saved. The
    /// stick keeps the network and the devices stay in it.
    ///
    /// # Errors
    /// [`MeshError::NotSaved`]: it has stopped all the same.
    pub async fn stop(&self) -> Result<(), MeshError> {
        self.inner.stopped.send_replace(true);
        let mut tasks = std::mem::take(&mut *self.inner.tasks.lock());
        tasks.shutdown().await;
        self.inner.ncp.send_replace(None);
        self.inner.status.send_replace(MeshStatus::Stopped);
        self.inner.with(|state| state.listeners.clear());
        self.inner.save_devices().await
    }

    /// How the network is, now and later.
    #[must_use]
    pub fn status(&self) -> watch::Receiver<MeshStatus> {
        self.inner.status.subscribe()
    }

    /// The devices that have told what they are, in the order of their
    /// addresses, and whether each can be reached.
    #[must_use]
    pub fn devices(&self) -> Vec<(Device, bool)> {
        self.inner.with(|state| state.ready())
    }

    /// The devices that have joined and have not told yet what they are, in the
    /// order of their addresses.
    #[must_use]
    pub fn newcomers(&self) -> Vec<Eui64> {
        let is_new = |known: &Known| !known.is_ready() && !known.device.left;
        let mut found: Vec<_> = self
            .inner
            .with(|state| addresses(state, is_new))
            .into_iter()
            .collect();
        found.sort_unstable();
        found
    }

    /// The devices as [`devices`](Self::devices) has them, and everything that
    /// happens from then on.
    #[must_use]
    pub fn subscribe(&self) -> (Vec<(Device, bool)>, mpsc::UnboundedReceiver<MeshEvent>) {
        let (listener, events) = mpsc::unbounded_channel();
        let devices = self.inner.with(|state| {
            state.listeners.push(listener);
            state.ready()
        });
        (devices, events)
    }

    /// Form a new network although another one is lost with that: the one the
    /// stick has, or the one of the devices that are known, whose key or whose
    /// stick is not there any more. Those devices have to be added again.
    ///
    /// This is for once. It holds until the new network is there or could not be
    /// formed, and never for the next time.
    ///
    /// # Errors
    /// [`MeshError::NothingToReplace`]: nothing is in the way of the network.
    /// [`MeshError::NotReady`]: it has not come about within a minute.
    pub async fn begin_anew(&self) -> Result<(), MeshError> {
        /// However this ends, also if nobody waits any more.
        struct Agreed<'a>(&'a AtomicBool);
        impl Drop for Agreed<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        const PATIENCE: Duration = Duration::from_secs(60);
        if !self.inner.is_in_the_way.load(Ordering::Acquire) {
            return Err(MeshError::NothingToReplace);
        }
        self.inner.is_agreed.store(true, Ordering::Release);
        let _agreed = Agreed(&self.inner.is_agreed);
        self.inner.hurry.notify_one();
        let mut status = self.status();
        let is_there = status.wait_for(|status| matches!(status, MeshStatus::Running { .. }));
        match tokio::time::timeout(PATIENCE, is_there).await {
            Ok(Ok(_)) => Ok(()),
            _ => Err(MeshError::NotReady),
        }
    }

    /// Let new devices join for `time`, up to 254 seconds. It ends by itself.
    /// Called again, the time starts again.
    ///
    /// The Base Device Behavior asks for at least 180 seconds (5.1.2).
    ///
    /// # Errors
    /// The stick is not ready, or `time` is too long or nothing.
    pub async fn permit_join(&self, time: Duration) -> Result<(), MeshError> {
        self.inner.open(time, None).await
    }

    /// Let the device `address` join for `time` with the code on its label, and
    /// no device without a code.
    ///
    /// # Errors
    /// As [`permit_join`](Self::permit_join), and also if the code is mistyped
    /// or the stick cannot use it.
    pub async fn permit_join_with_code(
        &self,
        address: Eui64,
        code: &InstallCode,
        time: Duration,
    ) -> Result<(), MeshError> {
        if !code.crc_valid() {
            return Err(MeshError::Code);
        }
        self.inner.open(time, Some((address, code))).await
    }

    /// Let no new devices join any more.
    ///
    /// # Errors
    /// The stick is not ready. Then nobody can join either.
    pub async fn stop_joining(&self) -> Result<(), MeshError> {
        self.inner.close(None).await
    }

    /// Ask a device to leave, and forget it. Returns whether it has heard that:
    /// one that has not may come back when it has power again.
    ///
    /// # Errors
    /// [`MeshError::NoDevice`], or it cannot be saved.
    pub async fn remove(&self, address: Eui64) -> Result<bool, MeshError> {
        self.inner.remove(address).await
    }

    /// Send a command of a cluster to a device. It is done when the device has
    /// the command, not when it has obeyed. A little later the device is asked
    /// how it is, which comes as [`MeshEvent::Value`].
    ///
    /// # Errors
    /// The device cannot be reached.
    pub async fn command(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        command: u8,
        payload: &[u8],
    ) -> Result<(), MeshError> {
        self.inner
            .command(address, endpoint, cluster, command, payload)
            .await?;
        self.inner.with_known(address, |known| {
            *known.commands.entry(endpoint).or_default() += 1;
        });
        self.inner.look_later(address, endpoint, Duration::ZERO);
        Ok(())
    }

    #[cfg(feature = "home")]
    pub(crate) fn timing(&self) -> Timing {
        self.inner.config.timing
    }

    /// Send a command of a cluster that is answered with whether the device
    /// obeys, as those of a lock are. It is not sent again once it has arrived.
    ///
    /// # Errors
    /// [`MeshError::Refused`]: the device says no. [`MeshError::NoReply`]: it has
    /// the command, and says nothing. Otherwise it cannot be reached.
    #[cfg(feature = "home")]
    pub(crate) async fn order(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        command: u8,
        payload: &[u8],
    ) -> Result<(), MeshError> {
        self.inner
            .order(address, endpoint, cluster, command, payload)
            .await
    }

    /// Ask a device for the values of attributes, now or not at all: a sleeping one
    /// is not waited for.
    #[cfg(feature = "home")]
    pub(crate) async fn read_now(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        attributes: &[u16],
    ) -> Result<Vec<(u16, AttributeValue)>, MeshError> {
        self.inner
            .read(address, endpoint, cluster, attributes, Urgency::Order)
            .await
    }

    /// Give attributes of a device other values, all of them or an error. A little
    /// later the device is asked how it is, as after a [command](Self::command).
    ///
    /// # Errors
    /// The device cannot be reached, or refuses one of them.
    pub async fn write(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        writes: Vec<(u16, AttributeValue)>,
    ) -> Result<(), MeshError> {
        let written = self.inner.write(address, endpoint, cluster, writes).await;
        // One of them may have been taken all the same.
        self.inner.with_known(address, |known| {
            *known.commands.entry(endpoint).or_default() += 1;
        });
        self.inner.look_later(address, endpoint, Duration::ZERO);
        written
    }

    /// Whether nobody expects the device `address` back: somebody has removed
    /// it, or it was lost with its network a month ago. That it is not in the
    /// list does not say so, because the list can be an older copy.
    #[cfg(feature = "home")]
    pub(crate) fn is_gone(&self, address: Eui64) -> bool {
        const MONTH: u64 = 30 * 24 * 3600;
        self.inner.with(|state| match state.gone.get(&address) {
            None => false,
            Some(None) => true,
            // The clock was not set then, and nobody knows how long that is ago.
            Some(Some(since)) if *since < SET => false,
            Some(Some(since)) => seconds().saturating_sub(*since) >= MONTH,
        })
    }

    /// Ask a device how it is once a command that takes it `lasts` is carried
    /// out.
    #[cfg(feature = "home")]
    pub(crate) fn look_after(&self, address: Eui64, endpoint: u8, lasts: Duration) {
        self.inner.look_later(address, endpoint, lasts);
    }

    /// Ask a device for the values of attributes. They come as
    /// [`MeshEvent::Value`] as well.
    ///
    /// # Errors
    /// The device cannot be reached or does not answer. A sleeping one is
    /// waited for.
    pub async fn read(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        attributes: &[u16],
    ) -> Result<Vec<(u16, AttributeValue)>, MeshError> {
        self.inner
            .read(address, endpoint, cluster, attributes, Urgency::Wish)
            .await
    }
}

impl std::fmt::Debug for Mesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mesh")
            .field("port", &self.inner.config.port)
            .finish_non_exhaustive()
    }
}

impl State {
    fn ready(&self) -> Vec<(Device, bool)> {
        let mut devices: Vec<_> = self
            .devices
            .values()
            .filter(|known| known.is_ready())
            .map(|known| (known.device.clone(), known.available))
            .collect();
        devices.sort_by_key(|(device, _)| device.address);
        devices
    }
}

impl Inner {
    /// Look at what is known, or change it. Everybody else waits meanwhile.
    fn with<T>(&self, what: impl FnOnce(&mut State) -> T) -> T {
        what(&mut self.state.lock())
    }

    /// The same for one device, if there is such a one.
    fn with_known<T>(&self, address: Eui64, what: impl FnOnce(&mut Known) -> T) -> Option<T> {
        self.with(|state| state.devices.get_mut(&address).map(what))
    }

    /// Whoever waits for the answer to `question`.
    fn asker(&self, question: Question) -> Option<oneshot::Sender<Vec<u8>>> {
        self.questions.lock().remove(&question)
    }
}

/// The addresses among `devices` for which `what` is true.
fn addresses(state: &State, what: impl Fn(&Known) -> bool) -> HashSet<Eui64> {
    state
        .devices
        .iter()
        .filter(|(_, known)| what(known))
        .map(|(address, _)| *address)
        .collect()
}
