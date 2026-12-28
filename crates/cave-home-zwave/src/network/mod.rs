// SPDX-License-Identifier: Apache-2.0
//! A network of devices: who is in it, with which key each one speaks, and how
//! devices join and leave.
//!
//! - [`Network::start`] takes a stick that has started and the data folder. The
//!   keys of a new network are made there, once, and are saved before any
//!   device gets one.
//! - [`Network::join`] lets one device in, with the number on its label if it
//!   has one. [`Network::expect`] is for devices that ask by themselves as soon
//!   as they have power: whoever has read their label need not stand next to
//!   them.
//! - [`Network::leave`] lets one out, and [`Network::forget`] removes one that
//!   does not answer any more.
//! - [`Network::tell`] and [`Network::ask`] speak to a device with its key.
//!
//! A device whose keys are not as they should be stays in the network, because
//! only somebody at the device can take it out. Until then the home neither
//! listens to it nor speaks to it: [`Device::trouble`].
//!
//! The order of the steps and how long each may take follow node-zwave-js
//! 15.34.1 (MIT, Copyright (c) 2018-2024 `AlCalzone`), package `zwave-js`. What
//! differs is which keys a device gets: `docs/adr/ADR-049` says why.

mod agree;
mod device;
mod door;
mod file;
mod speak;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};

pub use device::{Device, Kind, Trouble};
pub use door::Step;
pub use file::{DEVICES_FILE, NETWORK_FILE};

use crate::security::two::{Level, Sealing, Session, Unread};
use crate::security::zero::{Cloak, Given};
use crate::security::{Class, Label, NoChance, Way};
use crate::serial::stick::NewsOfStick;
use crate::serial::{Message, News, Stick, StickError};
use file::{Devices, Folder, StoredNetwork};
use speak::{Heard, Waiter};

/// Why something in the network is not possible. The texts are for a person.
#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("the Z-Wave stick does not work ({0}) — pull it out, put it in and wait a minute")]
    Stick(#[from] StickError),
    #[error(
        "this is not the Z-Wave stick your devices know — plug the earlier one in, or put a saved \
         copy of `{}` back that belongs to this one",
        path.display()
    )]
    OtherStick { path: PathBuf },
    #[error(
        "`{}` is missing, and without it your Z-Wave devices cannot be reached safely — put a \
         saved copy of it back",
        path.display()
    )]
    NetworkFileMissing { path: PathBuf },
    #[error(
        "`{}` cannot be read ({reason}) — make the file readable for cave-home",
        path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },
    #[error("`{}` is damaged — put a saved copy of it back", path.display())]
    Damaged { path: PathBuf },
    #[error("`{}` is from a newer version of cave-home — update cave-home", path.display())]
    Newer { path: PathBuf },
    #[error(
        "`{}` cannot be saved ({reason}) — make the data folder writable for cave-home",
        path.display()
    )]
    NotSaved { path: PathBuf, reason: io::Error },
    #[error("this computer cannot make safe keys ({0})")]
    NoKeys(#[from] NoChance),
    #[error(
        "another hub lets devices into this Z-Wave network — add the device there, or remove this \
         stick from that network"
    )]
    NotTheKeeper,
    #[error("a device is being added or removed just now — wait until that has finished")]
    Busy,
    #[error("no device has come — press the button on the device, close to the hub, and try again")]
    Nobody,
    #[error("it was stopped, and nothing has been changed")]
    Stopped,
    #[error("the device was lost on the way — bring it closer to the hub and try again")]
    Lost,
    #[error("there is no such device in the Z-Wave network")]
    NoDevice,
    #[error("the device answers — remove it with its button")]
    Answers,
    #[error("the Z-Wave stick has not removed the device — wait a minute and try again")]
    NotRemoved,
    #[error("the device is not used: {}", .0.say(crate::label::Lang::En))]
    NotUsed(Trouble),
    #[error("the device does not answer — check that it has power, and try again")]
    NoAnswer,
}

/// How long the network waits. The defaults are those of node-zwave-js, but for
/// the time that the door is open: there it is as long as somebody likes.
#[derive(Clone, Copy, Debug)]
pub struct Waits {
    /// For somebody to press the button of a device.
    pub button: Duration,
    /// For the next word of the stick about a device that was found.
    pub found: Duration,
    /// For the next step while a device gets its keys.
    pub step: Duration,
    /// For a person to enter the number.
    pub number: Duration,
    /// For the beginning that a device gives for new numbers.
    pub nonce: Duration,
    /// For a device to say that it has not understood something.
    pub doubt: Duration,
    /// For the answer of a device.
    pub answer: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            button: Duration::from_secs(120),
            found: Duration::from_secs(60),
            step: Duration::from_secs(10),
            number: Duration::from_secs(240),
            nonce: Duration::from_secs(5),
            doubt: Duration::from_millis(500),
            answer: Duration::from_secs(5),
        }
    }
}

/// What happens in the network.
#[derive(Debug)]
pub enum Event {
    /// A device has said something.
    Command {
        node: u8,
        /// The key it was said with; `None` if anybody can have said it.
        key: Option<Class>,
        /// Class, number and body.
        command: Vec<u8>,
    },
    /// A device that was [expected](Network::expect) has joined.
    Joined(Device),
    /// One that was expected has tried it, and it did not work.
    NotJoined(NetworkError),
    /// The stick has started afresh by itself and has to be started again.
    Restarted,
}

/// How many events are kept for whoever does not read them.
const EVENTS: usize = 1024;

/// The events of a network. They end with the stick, or if there are more than
/// can be kept: nothing is left out without a word. The network has to be
/// started again then.
#[derive(Debug)]
pub struct Events(mpsc::Receiver<Event>);

impl Events {
    /// The next one; `None` when the line to the stick has ended.
    pub async fn next(&mut self) -> Option<Event> {
        self.0.recv().await
    }
}

/// A running network. A clone is the same one.
#[derive(Clone, Debug)]
pub struct Network {
    inner: Arc<Inner>,
}

struct Inner {
    stick: Stick,
    folder: Folder,
    waits: Waits,
    state: Mutex<State>,
    /// Held while a device joins or leaves.
    door: Arc<tokio::sync::Mutex<()>>,
    /// Held by whoever speaks to a device with a key, for each device: what one
    /// says must not get between the steps of another.
    lanes: Mutex<BTreeMap<u8, Arc<tokio::sync::Mutex<()>>>>,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner").finish_non_exhaustive()
    }
}

struct State {
    network: StoredNetwork,
    devices: BTreeMap<u8, Device>,
    sessions: BTreeMap<u8, Session>,
    given: Given,
    /// The device that is getting its keys.
    joining: Option<Joining>,
    waiting: Vec<Waiter>,
    /// Who hears what the stick says about the door.
    bell: Option<mpsc::UnboundedSender<Message>>,
    /// How often a device that was expected has tried in vain.
    in_vain: BTreeMap<Label, u32>,
    /// `None` once the events have ended.
    tell: Option<mpsc::Sender<Event>>,
}

/// What a device that is getting its keys can speak with.
struct Joining {
    node: u8,
    /// The key that only the two have.
    agreed: Option<Sealing>,
    /// The one that it has just got.
    new: Option<Class>,
}

impl Network {
    /// Begin with a stick that has started. A network that has no keys yet gets
    /// them now.
    ///
    /// # Errors
    /// The file of the network cannot be used, or belongs to another stick.
    /// Nothing has been changed then.
    pub async fn start(
        stick: Stick,
        news: NewsOfStick,
        folder: &Path,
        waits: Waits,
    ) -> Result<(Self, Events), NetworkError> {
        let folder = Folder::new(folder.to_owned());
        let home_id = stick.info().home_id;
        let of_folder = folder.clone();
        let (network, kept) = on_disk(move || {
            let kept = of_folder.devices()?;
            let path = of_folder.network_file();
            let network = match of_folder.network()? {
                Some(network) if network.home_id == home_id => network,
                Some(_) => return Err(NetworkError::OtherStick { path }),
                None if !kept.is_empty() => return Err(NetworkError::NetworkFileMissing { path }),
                None => {
                    let network = StoredNetwork {
                        home_id,
                        keys: crate::security::Keys::new()?,
                        expected: Vec::new(),
                    };
                    of_folder.save_network(&network)?;
                    network
                }
            };
            Ok((network, kept))
        })
        .await?;
        // The stick knows best who is in the network.
        let devices = kept
            .into_iter()
            .filter(|device| stick.info().nodes.contains(&device.node))
            .map(|device| (device.node, device))
            .collect();
        let (tell, events) = mpsc::channel(EVENTS);
        let inner = Arc::new(Inner {
            stick,
            folder,
            waits,
            state: Mutex::new(State {
                network,
                devices,
                sessions: BTreeMap::new(),
                given: Given::default(),
                joining: None,
                waiting: Vec::new(),
                bell: None,
                in_vain: BTreeMap::new(),
                tell: Some(tell),
            }),
            door: Arc::default(),
            lanes: Mutex::default(),
        });
        tokio::spawn(speak::listen(Arc::downgrade(&inner), news));
        inner.listen_for_expected().await?;
        Ok((Self { inner }, Events(events)))
    }

    /// The devices of the network that have joined with this home.
    #[must_use]
    pub fn devices(&self) -> Vec<Device> {
        self.inner.state().devices.values().cloned().collect()
    }

    /// One of them.
    #[must_use]
    pub fn device(&self, node: u8) -> Option<Device> {
        self.inner.state().devices.get(&node).cloned()
    }

    /// Say something to a device, with its key if it has one.
    ///
    /// # Errors
    /// It does not answer, or is not used.
    pub async fn tell(&self, node: u8, command: &[u8]) -> Result<(), NetworkError> {
        let key = self.inner.key_of(node)?;
        self.inner
            .say(node, key.into(), command, None)
            .await
            .map(drop)
    }

    /// Ask a device something, and get the command with this number of the same
    /// class.
    ///
    /// # Errors
    /// It does not answer, or is not used.
    pub async fn ask(
        &self,
        node: u8,
        question: &[u8],
        answer: u8,
    ) -> Result<Vec<u8>, NetworkError> {
        let key = self.inner.key_of(node)?;
        let class = question.first().copied().unwrap_or_default();
        let wanted = Some((class, answer));
        let heard = self.inner.say(node, key.into(), question, wanted).await?;
        heard.ok_or(NetworkError::NoAnswer)
    }
}

/// With what something is said.
#[derive(Clone, Debug)]
enum With {
    Nothing,
    /// Security 0, with the key of the network or that before it.
    Zero(ZeroKey),
    Two(Level),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ZeroKey {
    /// All devices have the same before they get one.
    First,
    Own,
}

impl From<Option<Class>> for With {
    fn from(key: Option<Class>) -> Self {
        match key {
            None => Self::Nothing,
            Some(Class::Legacy) => Self::Zero(ZeroKey::Own),
            Some(class) => Self::Two(Level::Of(class)),
        }
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The key of a device that is used.
    fn key_of(&self, node: u8) -> Result<Option<Class>, NetworkError> {
        let known = self
            .state()
            .devices
            .get(&node)
            .map(|device| (device.key, device.trouble));
        match known {
            Some((key, None)) => Ok(key),
            Some((_, Some(trouble))) => Err(NetworkError::NotUsed(trouble)),
            None => Err(NetworkError::NoDevice),
        }
    }

    fn way_to(&self, node: u8) -> Way {
        let info = self.stick.info();
        Way {
            home_id: info.home_id,
            from: info.own_node,
            to: node,
        }
    }

    fn way_from(&self, node: u8) -> Way {
        let Way { home_id, from, to } = self.way_to(node);
        Way {
            home_id,
            from: to,
            to: from,
        }
    }

    async fn save_devices(&self) -> Result<(), NetworkError> {
        let devices = self.state().devices.values().cloned().collect();
        let folder = self.folder.clone();
        on_disk(move || folder.save_devices(&Devices { devices })).await
    }

    /// Change the list of labels that are expected, and save it. If that is not
    /// possible, the list is as before.
    async fn change_expected(
        &self,
        change: impl FnOnce(&mut Vec<Label>) + Send,
    ) -> Result<(), NetworkError> {
        let mut network = self.state().network.clone();
        change(&mut network.expected);
        let (folder, new) = (self.folder.clone(), network.clone());
        on_disk(move || folder.save_network(&new)).await?;
        self.state().network = network;
        Ok(())
    }
}

/// Do something with files where it holds up nobody.
async fn on_disk<T: Send + 'static>(
    what: impl FnOnce() -> Result<T, NetworkError> + Send + 'static,
) -> Result<T, NetworkError> {
    // If it does not come to its end, the program ends.
    let ended = tokio::task::spawn_blocking(what).await;
    ended.unwrap_or(Err(NetworkError::Stopped))
}

impl State {
    /// The keys that a device may speak with now, for Security 2.
    fn levels(&self, node: u8) -> Vec<(Level, Sealing)> {
        let of = |class| (Level::Of(class), Sealing::from(self.network.keys.of(class)));
        if let Some(joining) = self.joining.as_ref().filter(|its| its.node == node) {
            let agreed = joining.agreed.clone();
            let agreed = agreed.map(|sealing| (Level::Joining, sealing));
            return agreed.into_iter().chain(joining.new.map(of)).collect();
        }
        let key = self.devices.get(&node).and_then(|device| device.key);
        let key = key.filter(|class| *class != Class::Legacy);
        key.map(of).into_iter().collect()
    }

    fn sealing(&self, node: u8, level: Level) -> Option<Sealing> {
        let mut levels = self.levels(node).into_iter();
        levels.find_map(|(its, sealing)| (its == level).then_some(sealing))
    }

    fn session(&mut self, node: u8) -> Result<&mut Session, NoChance> {
        match self.sessions.entry(node) {
            std::collections::btree_map::Entry::Occupied(session) => Ok(session.into_mut()),
            std::collections::btree_map::Entry::Vacant(place) => Ok(place.insert(Session::new()?)),
        }
    }

    /// What a device is told that has lost count, or of which the home has.
    /// `question` is what it has asked with. `None` if it has no key, or has
    /// asked the same before.
    fn beginning(&mut self, node: u8, question: Option<&[u8]>) -> Option<Vec<u8>> {
        if self.levels(node).is_empty() {
            return None;
        }
        // Without random numbers nothing can be said. The device asks again.
        let session = self.session(node).ok()?;
        if question.is_some_and(|question| !session.is_asked(question)) {
            return None;
        }
        session.report().ok()
    }

    /// Take the beginning that a device has given. `false` if it is none.
    fn take_beginning(&mut self, node: u8, command: &[u8]) -> bool {
        self.session(node)
            .is_ok_and(|session| session.take(command))
    }

    /// The question for a beginning, if the home needs one to go on.
    fn question(&mut self, node: u8, level: Level) -> Result<Option<Vec<u8>>, NoChance> {
        let session = self.session(node)?;
        Ok(session.needs_nonce(level).then(|| session.ask()))
    }

    /// Encrypt something for a device.
    fn seal(&mut self, way: Way, level: Level, plain: &[u8]) -> Result<Vec<u8>, NetworkError> {
        let sealing = self.sealing(way.to, level).ok_or(NetworkError::NoDevice)?;
        let session = self.session(way.to)?;
        let sealed = session.seal((level, &sealing), way, plain, Instant::now())?;
        sealed.ok_or(NetworkError::NoAnswer)
    }

    /// Read what a device has encrypted. `None` if it has no key.
    fn open(
        &mut self,
        way: Way,
        command: &[u8],
        now: Instant,
    ) -> Option<Result<(Level, Vec<u8>), Unread>> {
        let levels = self.levels(way.from);
        let keys: Vec<_> = levels.iter().map(|(level, key)| (*level, key)).collect();
        if keys.is_empty() {
            return None;
        }
        let session = self.session(way.from).ok()?;
        Some(session.open(&keys, way, command, now))
    }

    /// The same for Security 0.
    fn open_old(&mut self, way: Way, command: &[u8], now: Instant) -> Option<Vec<u8>> {
        let cloak = self.cloak(ZeroKey::Own);
        self.given.read(&cloak, way, command, now)
    }

    /// A number for the next message of a device with Security 0. `None` if it
    /// does not speak that way.
    fn number(&mut self, node: u8, now: Instant) -> Option<Vec<u8>> {
        let key = self.devices.get(&node).and_then(|device| device.key);
        let is_joining = self.joining.as_ref().is_some_and(|its| its.node == node);
        if key != Some(Class::Legacy) && !is_joining {
            return None;
        }
        self.given.number(node, now).ok()
    }

    fn cloak(&self, key: ZeroKey) -> Cloak {
        match key {
            ZeroKey::First => Cloak::before_a_key(),
            ZeroKey::Own => Cloak::from(self.network.keys.of(Class::Legacy)),
        }
    }

    /// Whether somebody waits for this, and has got it now.
    fn hand_over(&mut self, node: u8, heard: Heard) -> Option<Heard> {
        self.waiting.retain(|waiter| !waiter.reply.is_closed());
        let place = self
            .waiting
            .iter()
            .position(|waiter| waiter.node == node && waiter.wants(&heard));
        let Some(place) = place else {
            return Some(heard);
        };
        self.waiting.remove(place).reply.send(heard).err()
    }

    /// Wait for one of `commands`.
    fn wait_for(
        &mut self,
        node: u8,
        class: u8,
        commands: &[u8],
        is_sealed: bool,
    ) -> oneshot::Receiver<Heard> {
        let (reply, heard) = oneshot::channel();
        self.waiting.push(Waiter {
            node,
            class,
            commands: commands.to_vec(),
            is_sealed,
            reply,
        });
        heard
    }

    fn announce(&mut self, event: Event) {
        // Whoever listened may have gone, or does not read.
        if self
            .tell
            .as_ref()
            .is_some_and(|tell| tell.try_send(event).is_err())
        {
            self.tell = None;
        }
    }

    /// Forget how far the home was with a device.
    fn begin_anew(&mut self, node: u8) {
        self.sessions.remove(&node);
        self.given.forget(node);
    }
}

/// Whether the stick says something about the door.
const fn is_about_the_door(news: &News) -> bool {
    matches!(news, News::Other(message) if matches!(message.function, door::JOIN | door::LEAVE))
}
