// SPDX-License-Identifier: Apache-2.0
//! A radio stick for the tests: the other end of the serial link and of EZSP
//! on a socket of this computer, with a small network behind it.
//!
//! The frames are put together from the "EZSP Reference Guide" of Silicon Labs
//! (version 8.2.0 for protocol 14 and later) and, for the protocols before
//! that, from the layouts of UG100 as the MIT-licensed crate `ezsp` 24.0.0 has
//! them. A real stick has not been asked.

use crate::ash::{Ash, Heard};
use crate::devices::{Device, HUB, NOWHERE, Said};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// The key every device knows before it joins (`ZigBeeAlliance09`).
pub const WELL_KNOWN: [u8; 16] = *b"ZigBeeAlliance09";

/// How bad the line is: one frame in so many is lost, doubled, or damaged.
#[derive(Clone, Copy, Default)]
pub struct Noise {
    pub one_in: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub key: Vec<u8>,
    pub link_key: Vec<u8>,
    pub options: u16,
    pub extended_pan_id: Vec<u8>,
    pub pan_id: u16,
    pub channel: u8,
}

/// What is wrong with a stick.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It is pulled out before it has formed a network.
    GoesBeforeForming,
    /// The cable is out on its way: nothing arrives, and nobody says so.
    CutOff,
    /// It goes on although the hub is busy.
    NeverWaits,
    /// It does not get to know that messages have arrived.
    ConfirmsNothing,
}

/// What the stick and its network are at the moment.
pub struct World {
    pub address: u64,
    pub protocol: u8,
    /// Whether an APS frame has a radius in it. The document has one, and it
    /// is not certain that a stick does.
    pub has_radius: bool,
    pub network: Option<Network>,
    pub formed: u32,
    pub frame_counter: u32,
    pub policy: BTreeMap<u8, u8>,
    pub configuration: BTreeMap<u8, u16>,
    pub endpoints: Vec<u8>,
    /// For how many keys of devices that join with a code it has room. It does
    /// not say so when there is none.
    pub room_for_keys: usize,
    /// Those keys.
    pub keys: HashMap<u64, Vec<u8>>,
    pub announcements_are_lost: bool,
    /// How many messages went to somebody who does not hear them.
    pub lost: u32,
    /// How often the hub has asked for the frame counter.
    pub counted: u32,
    pub fault: Option<Fault>,
    pub open_until: Option<Instant>,
    /// For how long routers were told to let devices join.
    pub told_routers: Vec<u8>,
    pub devices: Vec<Device>,
    /// Whether the stick is in the hub. Nobody can connect to it otherwise.
    pub plugged: bool,
    pub noise: Noise,
    pub connections: u32,
    /// How many of them have ended.
    pub ended: u32,
    /// How often the hub has said that it is busy.
    pub held: u32,
    /// Commands that are not in the documents that were read.
    pub unknown: Vec<u16>,
    /// Refuse this many messages because there is no room for them.
    pub no_room: u32,
    /// How long a device that does not listen is waited for. Real sticks take
    /// much longer.
    pub patience: Duration,
    /// Messages that wait for their time.
    later: VecDeque<(Instant, Callback)>,
    pending_security: Option<Network>,
    stage: Stage,
    random: u32,
    next_short: u16,
}

/// How far the hub has got since the stick has started.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Fresh,
    /// It has named the right version.
    Agreed,
    /// And the network is up.
    Up,
}

enum Callback {
    StackUp,
    StackDown,
    Update {
        device: u64,
        status: u8,
        /// `sl_zigbee_join_decision_t`: 0 lets it in, 2 does not.
        decision: u8,
    },
    Said {
        short: u16,
        broadcast: bool,
        said: Said,
    },
    Sent {
        short: u16,
        aps: Vec<u8>,
        tag: u16,
        arrived: bool,
    },
    Energy(u8, i8),
    Scanned,
}

pub struct Stick {
    pub port: SocketAddr,
    world: Arc<Mutex<World>>,
    changed: Arc<Notify>,
    task: JoinHandle<()>,
}

impl Drop for Stick {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl World {
    const fn is_wide(&self) -> bool {
        self.protocol >= 14
    }

    /// OK or not, in the width of the version.
    fn status(&self, narrow: u8, wide: u32) -> Vec<u8> {
        if self.is_wide() {
            wide.to_le_bytes().to_vec()
        } else {
            vec![narrow]
        }
    }

    fn ok(&self) -> Vec<u8> {
        self.status(0, 0)
    }

    pub fn device(&mut self, address: u64) -> &mut Device {
        let place = self
            .devices
            .iter()
            .position(|device| device.address == address);
        &mut self.devices[place.unwrap_or(0)]
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open_until.is_some_and(|until| Instant::now() < until)
    }

    /// Have the stick tell something of no meaning.
    pub fn chatter(&mut self, number: i8) {
        self.at(Duration::ZERO, Callback::Energy(11, number));
    }

    fn at(&mut self, delay: Duration, callback: Callback) {
        self.later.push_back((Instant::now() + delay, callback));
    }

    fn say(&mut self, address: u64, said: Vec<Said>) {
        let device = self.device(address);
        let (short, delay) = (device.short, device.delay);
        for said in said {
            self.at(
                delay,
                Callback::Said {
                    short,
                    broadcast: false,
                    said,
                },
            );
        }
    }

    /// Have a device do something of its own accord. What it says arrives, and
    /// while it speaks it listens.
    pub fn act(&mut self, address: u64, what: impl FnOnce(&mut Device) -> Vec<Said>) -> usize {
        let device = self.device(address);
        let said = what(device);
        let count = said.len();
        self.say(address, said);
        count
    }

    fn announce(&mut self, address: u64, status: u8) {
        let device = self.device(address);
        let mut message = vec![1];
        message.extend(device.short.to_le_bytes());
        message.extend(address.to_le_bytes());
        message.push(if device.sleepy { 0x80 } else { 0x8e });
        let short = device.short;
        self.at(
            Duration::ZERO,
            Callback::Update {
                device: address,
                status,
                decision: 0,
            },
        );
        if self.announcements_are_lost {
            return;
        }
        self.at(
            Duration::from_millis(5),
            Callback::Said {
                short,
                broadcast: true,
                said: (0, 0x0013, 0, message),
            },
        );
    }

    const fn new_short(&mut self) -> u16 {
        self.next_short = self.next_short.wrapping_add(0x0101);
        self.next_short
    }

    /// Have a device look for a network to join. Returns whether it is in.
    pub fn join(&mut self, device: Device) -> bool {
        let address = device.address;
        if !self.devices.iter().any(|known| known.address == address) {
            self.devices.push(device);
        }
        let policy = self.policy.get(&0).copied().unwrap_or(0);
        // "Allow joins", and "only with an entry in the transient key table".
        let own_key = self.device(address).code_key;
        let key_fits = match own_key {
            Some(key) => self.keys.get(&address).is_some_and(|known| *known == key),
            None => policy & 0x10 == 0 && self.link_key() == WELL_KNOWN,
        };
        if !self.is_open() || policy & 0x01 == 0 || !key_fits {
            return false;
        }
        self.device(address).short = self.new_short();
        self.announce(address, 1);
        true
    }

    /// Tell that a device has tried to join and was not let in.
    pub fn refuse(&mut self, device: Device) {
        let address = device.address;
        self.devices.push(device);
        self.device(address).short = self.new_short();
        self.at(
            Duration::ZERO,
            Callback::Update {
                device: address,
                status: 1,
                decision: 2,
            },
        );
    }

    fn link_key(&self) -> Vec<u8> {
        self.network
            .as_ref()
            .map(|network| network.link_key.clone())
            .unwrap_or_default()
    }

    /// Have a device come back with the network key it has, under another
    /// short address.
    pub fn rejoin(&mut self, address: u64) {
        self.device(address).short = self.new_short();
        self.device(address).listens = true;
        self.announce(address, 0);
    }

    /// Have a device come back with the short address of another one, which is
    /// without power and does not know.
    pub fn rejoin_as(&mut self, address: u64, earlier: u64) {
        let short = std::mem::replace(&mut self.device(earlier).short, NOWHERE);
        self.device(address).short = short;
        self.announce(address, 0);
    }

    pub fn leave(&mut self, address: u64) {
        self.device(address).short = NOWHERE;
        self.at(
            Duration::ZERO,
            Callback::Update {
                device: address,
                status: 2,
                // "No action": it only tells.
                decision: 3,
            },
        );
    }

    /// Whether this frame is lost, doubled or damaged, and how.
    fn line(&mut self, frame: Vec<u8>) -> Vec<Vec<u8>> {
        let Some(one_in) = self.noise.one_in else {
            return vec![frame];
        };
        // Always the same, so that a failure can be repeated.
        self.random = self.random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let chance = self.random >> 8;
        if chance % one_in != 0 {
            return vec![frame];
        }
        match (chance / one_in) % 3 {
            0 => Vec::new(),
            1 => vec![frame.clone(), frame],
            _ => {
                let mut frame = frame;
                let place = usize::try_from(chance / 7).unwrap_or(0) % frame.len();
                frame[place] ^= 0x04;
                vec![frame]
            }
        }
    }

    /// The parameters of a callback, and its frame id.
    fn callback(&self, callback: Callback) -> Option<(u16, Vec<u8>)> {
        let mut out = Vec::new();
        Some(match callback {
            Callback::StackUp => (0x0019, self.status(0x90, 0x15)),
            Callback::StackDown => (0x0019, self.status(0x91, 0x16)),
            Callback::Energy(channel, rssi) => (0x0048, vec![channel, rssi.to_le_bytes()[0]]),
            Callback::Scanned => {
                out.push(0);
                out.extend(self.ok());
                (0x001c, out)
            }
            Callback::Update {
                device,
                status,
                decision,
            } => {
                let short = self
                    .devices
                    .iter()
                    .find(|known| known.address == device)
                    .map_or(0, |known| known.short);
                out.extend(short.to_le_bytes());
                out.extend(device.to_le_bytes());
                out.extend([status, decision, 0, 0]);
                (0x0024, out)
            }
            Callback::Said {
                short,
                broadcast,
                said: (profile, cluster, endpoint, message),
            } => {
                out.push(if broadcast { 4 } else { 0 });
                out.extend(profile.to_le_bytes());
                out.extend(cluster.to_le_bytes());
                out.extend([endpoint, u8::from(profile != 0), 0x40, 0x01, 0, 0, 7]);
                let count = u8::try_from(message.len()).ok()?;
                if self.is_wide() {
                    if self.has_radius {
                        out.push(30);
                    }
                    out.extend(short.to_le_bytes());
                    out.extend([0xff; 10]);
                    out.extend([200, 0xc4, 1, 2, 3, 4]);
                } else {
                    out.extend([200, 0xc4]);
                    out.extend(short.to_le_bytes());
                    out.extend([0xff, 0xff]);
                }
                out.push(count);
                out.extend(message);
                // As sticks do that nobody can say why.
                out.push(0);
                (0x0045, out)
            }
            Callback::Sent {
                short,
                aps,
                tag,
                arrived,
            } => {
                let status = if arrived {
                    self.ok()
                } else {
                    self.status(0x66, 0x0c02)
                };
                if self.is_wide() {
                    out.extend(&status);
                }
                out.push(0);
                out.extend(short.to_le_bytes());
                out.extend(aps);
                if self.is_wide() {
                    out.extend(tag.to_le_bytes());
                } else {
                    out.push(tag.to_le_bytes()[0]);
                    out.extend(&status);
                }
                out.push(0);
                (0x003f, out)
            }
        })
    }

    /// The answer to a command, or `None` if there is no such command.
    fn command(&mut self, id: u16, parameters: &[u8]) -> Option<Vec<u8>> {
        let mut answer = self.ok();
        match id {
            0x0000 => {
                if parameters == [self.protocol] {
                    self.stage = self.stage.max(Stage::Agreed);
                }
                return Some(vec![self.protocol, 2, 0x00, 0x74]);
            }
            0x0002 => self.endpoints = parameters.to_vec(),
            0x0017 if self.network.is_some() => {
                self.stage = Stage::Up;
                self.at(Duration::from_millis(5), Callback::StackUp);
            }
            0x0017 => return Some(self.status(0x93, 0x17)),
            0x001a => self.scan(u32::from_le_bytes(parameters.get(1..5)?.try_into().ok()?)),
            0x001e => {
                let mut network = self.pending_security.take()?;
                network.extended_pan_id = parameters.get(..8)?.to_vec();
                network.pan_id = u16::from_le_bytes([parameters[8], parameters[9]]);
                network.channel = parameters[11];
                self.network = Some(network);
                self.formed += 1;
                self.stage = Stage::Up;
                self.at(Duration::from_millis(5), Callback::StackUp);
            }
            0x0020 => {
                self.network = None;
                self.stage = Stage::Agreed;
                self.at(Duration::ZERO, Callback::StackDown);
            }
            0x0022 => {
                let time = Duration::from_secs(parameters[0].into());
                self.open_until = Some(Instant::now() + time);
            }
            0x0026 => return Some(self.address.to_le_bytes().to_vec()),
            0x0028 => {
                let network = self.network.as_ref()?;
                answer.push(1);
                answer.extend(&network.extended_pan_id);
                answer.extend(network.pan_id.to_le_bytes());
                answer.extend([8, network.channel, 0, 0, 0, 0]);
                answer.extend((1_u32 << network.channel).to_le_bytes());
            }
            0x0034 | 0x0036 => return self.send(id == 0x0036, parameters),
            0x0053 => {
                let value = u16::from_le_bytes([parameters[1], parameters[2]]);
                self.configuration.insert(parameters[0], value);
            }
            0x0055 => {
                self.policy.insert(parameters[0], parameters[1]);
            }
            // It has a table entry for none of them.
            0x0061 => {
                answer = self.status(0x01, 0x01);
                answer.extend([0; 8]);
            }
            0x0068 => {
                if self.fault == Some(Fault::GoesBeforeForming) {
                    self.plugged = false;
                }
                self.pending_security = Some(Network {
                    options: u16::from_le_bytes([parameters[0], parameters[1]]),
                    link_key: parameters.get(2..18)?.to_vec(),
                    key: parameters.get(18..34)?.to_vec(),
                    ..Network::default()
                });
                if parameters.len() != 43 {
                    return Some(self.status(0x02, 0x21));
                }
            }
            0x00aa => {
                self.counted += 1;
                answer.push(4);
                answer.extend(self.frame_counter.to_le_bytes());
            }
            0x00ab => {
                if let [0x23, 4, counter @ ..] = parameters {
                    self.frame_counter = u32::from_le_bytes(counter.try_into().ok()?);
                }
            }
            0x0111 | 0x0113 if self.protocol >= 13 => return self.key_of_a_device(id, parameters),
            _ => {
                self.unknown.push(id);
                return None;
            }
        }
        Some(answer)
    }

    /// Keep or show the key of a device that joins with a code. From protocol 13
    /// on, with a wide status in every version.
    fn key_of_a_device(&mut self, id: u16, parameters: &[u8]) -> Option<Vec<u8>> {
        let address = u64::from_le_bytes(parameters.get(..8)?.try_into().ok()?);
        if id == 0x0113 {
            let is_there = self.keys.contains_key(&address);
            let status: u32 = if is_there { 0 } else { 0x2d };
            let mut answer = status.to_le_bytes().to_vec();
            answer.extend([0; 48]);
            return Some(answer);
        }
        if parameters.len() > 25 {
            // An address, a key and flags at most.
            self.unknown.push(id);
        }
        if self.keys.len() < self.room_for_keys {
            self.keys.insert(address, parameters.get(8..24)?.to_vec());
        }
        Some(vec![0; 4])
    }

    fn scan(&mut self, channels: u32) {
        for channel in (11..=26).filter(|channel| channels >> channel & 1 == 1) {
            // It is quietest on 20.
            let rssi = if channel == 20 { -90 } else { -60 };
            self.at(Duration::ZERO, Callback::Energy(channel, rssi));
        }
        self.at(Duration::from_millis(2), Callback::Scanned);
    }

    fn send(&mut self, broadcast: bool, parameters: &[u8]) -> Option<Vec<u8>> {
        let mut rest = parameters;
        let mut take = |count: usize| {
            let (taken, left) = rest.split_at_checked(count)?;
            rest = left;
            Some(taken.to_vec())
        };
        let short = if broadcast {
            if self.protocol >= 14 {
                take(2)?;
            }
            let short = take(2)?;
            if self.protocol >= 14 {
                take(1)?;
            }
            short
        } else {
            (take(1)? == [0]).then_some(())?;
            take(2)?
        };
        let short = u16::from_le_bytes([short[0], short[1]]);
        let aps = take(if self.protocol >= 14 && self.has_radius {
            12
        } else {
            11
        })?;
        if broadcast {
            take(1)?;
        }
        let tag = if self.protocol >= 14 {
            let tag = take(2)?;
            u16::from_le_bytes([tag[0], tag[1]])
        } else {
            take(1)?[0].into()
        };
        let count = take(1)?[0];
        let message = take(count.into())?;
        if !rest.is_empty() {
            // The hub counts otherwise than the stick.
            self.unknown.push(0x0034);
            return Some([self.status(0x02, 0x21), vec![0]].concat());
        }
        if self.no_room > 0 {
            self.no_room -= 1;
            return Some([self.status(0x72, 0x0c03), vec![0]].concat());
        }
        let profile = u16::from_le_bytes([aps[0], aps[1]]);
        let cluster = u16::from_le_bytes([aps[2], aps[3]]);
        let endpoint = aps[5];
        if broadcast {
            if (profile, cluster, short) == (0, 0x0036, 0xfffc) {
                self.told_routers.push(message[1]);
            }
            return Some([self.ok(), vec![0]].concat());
        }
        let there = self.devices.iter_mut().find(|device| device.short == short);
        let hears = there.filter(|device| device.listens);
        let sent = |arrived| Callback::Sent {
            short,
            aps: aps.clone(),
            tag,
            arrived,
        };
        if let Some(device) = hears {
            let address = device.address;
            // `SL_ZIGBEE_APS_OPTION_ENCRYPTION`
            if profile == 0x0104 && matches!(cluster, 0x0025 | 0x0101) && aps[6] & 0x20 == 0 {
                device.open_messages += 1;
            }
            let said = device.hear(profile, cluster, endpoint, &message);
            let is_known = self.fault != Some(Fault::ConfirmsNothing);
            self.at(Duration::ZERO, sent(is_known));
            self.say(address, said);
            if (profile, cluster) == (0, 0x0034) {
                self.leave(address);
            }
        } else {
            self.lost += 1;
            self.at(self.patience, sent(false));
        }
        Some([self.ok(), vec![0]].concat())
    }

    /// Take an EZSP frame and return the answer.
    fn ezsp(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        let sequence = *frame.first()?;
        // Before anything else the version, in the old form and then in ours.
        if self.stage == Stage::Fresh && frame.len() == 4 && frame[1..3] == [0, 0] {
            let mut answer = vec![sequence, 0x80, 0];
            answer.extend(self.command(0, &frame[3..])?);
            return Some(answer);
        }
        let [_, 0, 1, low, high, parameters @ ..] = frame else {
            self.unknown.push(0xffff);
            return None;
        };
        let id = u16::from_le_bytes([*low, *high]);
        let answered = if self.stage > Stage::Fresh || id == 0 {
            self.command(id, parameters)
        } else {
            None
        };
        // `invalidCommand` with "Invalid Frame ID" for what it does not know.
        let (id, answer) = answered.map_or_else(|| (0x0058, vec![0x36]), |answer| (id, answer));
        let mut out = vec![sequence, 0x80, 1];
        out.extend(id.to_le_bytes());
        out.extend(answer);
        Some(out)
    }

    /// What the stick writes at the moment. `None` if it has been pulled out.
    fn written(
        &mut self,
        ash: &mut Ash,
        held: &mut VecDeque<(u16, Vec<u8>)>,
        sequence: u8,
    ) -> Option<Vec<u8>> {
        if !self.plugged {
            return None;
        }
        held.extend(self.due());
        if self.fault == Some(Fault::CutOff) {
            ash.output.clear();
            return Some(Vec::new());
        }
        let is_held = ash.held_until.is_some_and(|until| Instant::now() < until);
        let is_held = is_held && self.fault != Some(Fault::NeverWaits);
        while !is_held && ash.has_room() {
            let Some((id, parameters)) = held.pop_front() else {
                break;
            };
            // "Asynchronous callback"
            let mut frame = vec![sequence, 0x90, 1];
            frame.extend(id.to_le_bytes());
            frame.extend(parameters);
            ash.send(frame);
        }
        ash.tick();
        let frames = std::mem::take(&mut ash.output);
        let frames = frames.into_iter().flat_map(|frame| self.line(frame));
        Some(frames.flatten().collect())
    }

    /// Take what the hub has written.
    fn read(&mut self, ash: &mut Ash, bytes: &[u8], sequence: &mut u8) {
        if self.fault == Some(Fault::CutOff) {
            return;
        }
        let before = ash.held_until;
        let heard = self.line(bytes.to_vec()).concat();
        for heard in ash.hear(&heard) {
            match heard {
                Heard::Reset => {
                    self.stage = Stage::Fresh;
                    self.policy.clear();
                    self.endpoints.clear();
                    self.keys.clear();
                    self.open_until = None;
                    self.later.clear();
                }
                Heard::Data(frame) => {
                    *sequence = frame[0];
                    if let Some(answer) = self.ezsp(&frame) {
                        ash.send(answer);
                    }
                }
            }
        }
        if ash.held_until > before {
            self.held += 1;
        }
    }

    fn due(&mut self) -> Vec<(u16, Vec<u8>)> {
        let now = Instant::now();
        let later = std::mem::take(&mut self.later);
        let (due, later) = later.into_iter().partition(|(at, _)| *at <= now);
        self.later = later;
        let due: VecDeque<(Instant, Callback)> = due;
        let stage = self.stage;
        due.into_iter()
            .filter(|(_, callback)| {
                stage == Stage::Up
                    || (stage == Stage::Agreed && !matches!(callback, Callback::Said { .. }))
            })
            .filter_map(|(_, callback)| self.callback(callback))
            .collect()
    }
}

impl Stick {
    /// A stick that speaks `protocol`, with no network yet.
    ///
    /// # Errors
    /// This computer has no port left for it.
    pub async fn new(protocol: u8) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?;
        let world = Arc::new(Mutex::new(World {
            address: HUB,
            protocol,
            has_radius: false,
            network: None,
            formed: 0,
            frame_counter: 4096,
            policy: BTreeMap::new(),
            configuration: BTreeMap::new(),
            endpoints: Vec::new(),
            room_for_keys: 1,
            keys: HashMap::new(),
            announcements_are_lost: false,
            lost: 0,
            counted: 0,
            fault: None,
            open_until: None,
            told_routers: Vec::new(),
            devices: Vec::new(),
            plugged: true,
            noise: Noise::default(),
            connections: 0,
            ended: 0,
            held: 0,
            unknown: Vec::new(),
            no_room: 0,
            patience: Duration::from_millis(40),
            later: VecDeque::new(),
            pending_security: None,
            stage: Stage::Fresh,
            random: 1,
            next_short: 0x1000,
        }));
        let changed = Arc::new(Notify::new());
        let (theirs, wake) = (world.clone(), changed.clone());
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                if lock(&theirs).plugged {
                    lock(&theirs).connections += 1;
                    // It ends when the hub hangs up or the stick is pulled out.
                    let _ = serve(socket, &theirs, &wake).await;
                    lock(&theirs).ended += 1;
                }
            }
        });
        Ok(Self {
            port,
            world,
            changed,
            task,
        })
    }

    /// Look at the stick and its network, or do something to them.
    pub fn with<T>(&self, what: impl FnOnce(&mut World) -> T) -> T {
        let done = what(&mut lock(&self.world));
        self.changed.notify_one();
        done
    }
}

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn serve(mut socket: TcpStream, world: &Mutex<World>, wake: &Notify) -> std::io::Result<()> {
    socket.set_nodelay(true)?;
    let mut ash = Ash::default();
    let mut buffer = [0_u8; 512];
    let mut sequence = 0;
    let mut held: VecDeque<(u16, Vec<u8>)> = VecDeque::new();
    loop {
        let Some(line) = lock(world).written(&mut ash, &mut held, sequence) else {
            return Ok(());
        };
        socket.write_all(&line).await?;
        let pause = if held.is_empty() { 5 } else { 1 };
        tokio::select! {
            read = socket.read(&mut buffer) => {
                let count = read?;
                if count == 0 {
                    return Ok(());
                }
                lock(world).read(&mut ash, &buffer[..count], &mut sequence);
            }
            () = tokio::time::sleep(Duration::from_millis(pause)) => {}
            () = wake.notified() => {}
        }
    }
}
