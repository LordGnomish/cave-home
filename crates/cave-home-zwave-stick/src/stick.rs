// SPDX-License-Identifier: Apache-2.0
//! The stick itself: a socket, and a world behind it that a test can change.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

use crate::device::Device;
use crate::frame::{ACK, CAN, FromHome, NAK, data, take};

/// Something that goes wrong.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// It says nothing at all.
    Deaf,
    /// It takes this order and does not answer it.
    NoAnswerTo(u8),
    /// It takes commands and never says what became of them.
    NoReport,
    /// It throws away as many orders, because it was about to speak itself.
    Collides(u32),
    /// It hears as many orders damaged.
    Mishears(u32),
    /// As many of its answers and news arrive damaged.
    Garbles(u32),
    /// It has no room for as many commands.
    IsFull(u32),
    /// Whoever wants to join or to leave gets lost on the way.
    LosesAtTheDoor,
}

/// What a stick does after a restart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Comeback {
    /// It says that it has started.
    Announced,
    /// It is there and says nothing.
    Silent,
    /// It is a USB device itself: it is gone for the computer, and says that it
    /// has started once the port is open again.
    Vanishes,
    /// It is gone, and does not come back.
    Leaves,
}

/// What it says when it has started: why, no watchdog, always listening, a
/// controller, no classes, and no Long Range.
const STARTED: [u8; 7] = [0x07, 0, 1, 2, 7, 0, 0];

/// How it is in the air between the stick and a device.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Air {
    #[default]
    Free,
    /// The device sleeps, or is too far away: as many commands do not arrive.
    Lost(u32),
    /// So much is going on that as many commands are not sent.
    Noisy(u32),
}

/// How devices behave that are not like most.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Manner {
    /// They leave by themselves when they have got no keys.
    LeavesWithoutKeys,
    /// They answer before the stick says that they have the question.
    AnswersFirst,
    /// They come in at the last moment, when the door is being closed.
    SlipIn,
}

/// The door of the network.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Door {
    #[default]
    Closed,
    /// For devices that ask by themselves.
    Listening,
    /// For one that joins or leaves.
    Open {
        /// The order that has opened it.
        function: u8,
        /// The number for its reports.
        number: u8,
    },
}

const JOIN: u8 = 0x4A;
const LEAVE: u8 = 0x4B;

/// What the stick is and what has happened to it.
#[derive(Debug)]
pub struct World {
    pub home_id: u32,
    pub own_node: u8,
    /// The devices in the network, and how they are reached.
    pub nodes: BTreeMap<u8, Air>,
    /// Those of them that answer.
    pub devices: BTreeMap<u8, Device>,
    /// Devices whose button somebody has pressed, so that they join as soon as
    /// the door is open.
    pub at_the_door: VecDeque<Device>,
    /// Devices that ask by themselves whether they may join.
    pub asking: Vec<Device>,
    door: Door,
    /// The device that has joined since the door was opened.
    joined: Option<u8>,
    /// What the devices do otherwise than most.
    pub manner: Option<Manner>,
    pub version: [u8; 3],
    pub functions: Vec<u8>,
    pub settings: Vec<u8>,
    /// Its role in the network, as it answers to 0x05. With 0x01 another
    /// controller lets devices in.
    pub role: u8,
    /// The number of the controller that keeps the list of the network, or 0.
    pub keeper: u8,
    pub fault: Option<Fault>,
    /// Whether there is a stick at all.
    pub plugged: bool,
    /// What it does after a restart.
    pub comeback: Comeback,
    /// How long a restart takes.
    pub restart: Duration,
    /// Whether a command takes as long to reach its device.
    pub is_slow: bool,
    /// How often it has started afresh.
    pub restarts: u32,
    pub connections: u32,
    /// How many octets the numbers of the devices have.
    pub octets: u8,
    /// What it was told that the home is.
    pub home: Vec<u8>,
    /// All orders, without what was damaged or thrown away.
    pub orders: Vec<(u8, Vec<u8>)>,
    /// The commands that have arrived at a device.
    pub arrived: Vec<(u8, Vec<u8>)>,
    /// How many of its frames the home has acknowledged and has not taken.
    pub taken: u32,
    pub not_taken: u32,
    /// What it is about to say.
    line: VecDeque<Vec<u8>>,
    /// Ends the connection once everything is said.
    hangs_up: bool,
}

impl Default for World {
    fn default() -> Self {
        Self {
            home_id: 0xC0FF_EE01,
            own_node: 1,
            nodes: BTreeMap::new(),
            devices: BTreeMap::new(),
            at_the_door: VecDeque::new(),
            asking: Vec::new(),
            door: Door::Closed,
            joined: None,
            manner: None,
            version: [7, 23, 2],
            functions: vec![
                0x02, 0x03, 0x05, 0x07, 0x08, 0x09, 0x0B, 0x13, 0x15, 0x16, 0x20, 0x4A, 0x4B, 0x51,
                0x54, 0x56, 0x61,
            ],
            settings: vec![0x01, 0x02, 0x20, 0x80],
            role: 0x08 | 0x20,
            keeper: 0,
            fault: None,
            plugged: true,
            comeback: Comeback::Announced,
            restart: Duration::from_millis(20),
            is_slow: false,
            restarts: 0,
            connections: 0,
            octets: 2,
            home: Vec::new(),
            orders: Vec::new(),
            arrived: Vec::new(),
            taken: 0,
            not_taken: 0,
            line: VecDeque::new(),
            hangs_up: false,
        }
    }
}

/// One of `count` is used up; whether there was one.
const fn use_up(count: &mut u32) -> bool {
    let had = *count > 0;
    *count = count.saturating_sub(1);
    had
}

/// The numbers as bits, the first of `octets` octets for `first`.
fn mask(numbers: impl IntoIterator<Item = u8>, first: u8, octets: usize) -> Vec<u8> {
    let mut mask = vec![0; octets];
    for number in numbers {
        let place = number - first;
        mask[usize::from(place / 8)] |= 1 << (place % 8);
    }
    mask
}

impl World {
    /// A device says something: class, number and body.
    pub fn say(&mut self, node: u8, command: &[u8]) {
        self.say_with(0x00, node, command);
    }

    /// The same with the octet that says how it was sent. The strength of the
    /// signal follows.
    pub fn say_with(&mut self, status: u8, node: u8, command: &[u8]) {
        let mut payload = vec![status, node, u8::try_from(command.len()).unwrap_or(0)];
        payload.extend_from_slice(command);
        payload.push(0xC4);
        self.news(0x04, &payload);
    }

    /// It says something of itself.
    pub fn news(&mut self, function: u8, payload: &[u8]) {
        self.line.push_back(data(0, function, payload));
    }

    /// It starts afresh without being asked.
    pub fn restart_by_itself(&mut self) {
        self.octets = 1;
        self.news(0x0A, &STARTED);
    }

    /// Somebody presses the button of a device that is to join.
    pub fn press(&mut self, device: Device) {
        self.at_the_door.push_back(device);
        self.look_at_the_door();
    }

    /// Somebody presses the button of a device that is to leave, or that
    /// belongs to another network and has the number 0 here.
    pub fn press_to_leave(&mut self, node: u8) {
        let Door::Open {
            function: LEAVE,
            number,
        } = self.door
        else {
            return;
        };
        self.news(LEAVE, &[number, 2, 0, 0]);
        if self.fault == Some(Fault::LosesAtTheDoor) {
            return self.news(LEAVE, &[number, 7, 0, 0]);
        }
        self.nodes.remove(&node);
        self.devices.remove(&node);
        self.news(LEAVE, &[number, 3, node, 0]);
        self.news(LEAVE, &[number, 6, node, 0]);
    }

    /// A device says something so that nobody else can read it.
    pub fn whisper(&mut self, node: u8, plain: &[u8]) {
        let way = (node, self.own_node, self.home_id);
        let Some(device) = self.devices.get_mut(&node) else {
            return;
        };
        for command in device.say(plain, way) {
            self.say(node, &command);
        }
    }

    /// Whoever waits comes in, if the door is open for joining.
    fn look_at_the_door(&mut self) {
        let Door::Open {
            function: JOIN,
            number,
        } = self.door
        else {
            return;
        };
        if self.manner == Some(Manner::SlipIn) {
            return;
        }
        if let Some(device) = self.at_the_door.pop_front() {
            self.let_in(number, device);
        }
    }

    fn let_in(&mut self, number: u8, mut device: Device) {
        // Nobody is found at once.
        self.line.push_back(Vec::new());
        self.news(JOIN, &[number, 2, 0, 0]);
        if self.fault == Some(Fault::LosesAtTheDoor) {
            return self.news(JOIN, &[number, 7, 0, 0]);
        }
        let is_free = |node: &u8| *node != self.own_node && !self.nodes.contains_key(node);
        let node = (2..=232).find(is_free).unwrap_or(232);
        let about = [&device.kind[..], &device.classes].concat();
        let length = u8::try_from(about.len()).unwrap_or(0);
        device.begins_anew();
        self.nodes.insert(node, Air::Free);
        self.devices.insert(node, device);
        self.joined = Some(node);
        self.news(JOIN, &[&[number, 3, node, length][..], &about].concat());
        self.news(JOIN, &[number, 5, node, 0]);
    }

    fn open_the_door(&mut self, payload: &[u8]) {
        let [kind, number, rest @ ..] = payload else {
            return;
        };
        match kind & 0x0F {
            1 => {
                self.door = Door::Open {
                    function: JOIN,
                    number: *number,
                };
                self.joined = None;
                self.news(JOIN, &[*number, 1, 0, 0]);
                self.look_at_the_door();
            }
            5 => {
                if let (Door::Open { number, .. }, Some(Manner::SlipIn)) = (self.door, self.manner)
                {
                    if let Some(device) = self.at_the_door.pop_front() {
                        self.let_in(number, device);
                    }
                }
                self.door = Door::Closed;
                if *number != 0 {
                    let node = self.joined.take().unwrap_or(0);
                    self.news(JOIN, &[*number, 6, node, 0]);
                }
            }
            8 => {
                self.joined = None;
                self.news(JOIN, &[*number, 1, 0, 0]);
                let names = self.asking.iter().position(|device| {
                    let (asking, answering) = device.names();
                    rest.strip_prefix(&asking) == Some(&answering[..])
                });
                if let Some(place) = names {
                    let device = self.asking.remove(place);
                    self.let_in(*number, device);
                }
            }
            9 => {
                self.door = Door::Listening;
                self.ask_to_join();
            }
            _ => {}
        }
    }

    /// Whether it listens for devices that ask by themselves.
    #[must_use]
    pub fn listens(&self) -> bool {
        self.door == Door::Listening
    }

    /// The devices that ask by themselves do so, as they do now and then.
    pub fn ask_to_join(&mut self) {
        if !self.listens() {
            return;
        }
        for device in self.asking.clone() {
            let (asking, _) = device.names();
            let length = u8::try_from(device.classes.len()).unwrap_or(0);
            let about = [&[length][..], &device.kind, &device.classes].concat();
            self.news(0x49, &[&[0x85, 0, 0][..], &asking, &about].concat());
        }
    }

    fn answer(&mut self, function: u8, payload: &[u8]) {
        self.line.push_back(data(1, function, payload));
    }

    /// What it does with a frame of the home.
    fn hear(&mut self, frame: FromHome) {
        let (function, payload) = match frame {
            FromHome::Ack => {
                self.taken += 1;
                return;
            }
            FromHome::Nak => {
                self.not_taken += 1;
                return;
            }
            FromHome::Damaged => return self.line.push_back(vec![NAK]),
            FromHome::Order { function, payload } => (function, payload),
        };
        let sign = match &mut self.fault {
            Some(Fault::Deaf) => return,
            Some(Fault::Collides(count)) => use_up(count).then_some(CAN),
            Some(Fault::Mishears(count)) => use_up(count).then_some(NAK),
            _ => None,
        };
        if let Some(sign) = sign {
            return self.line.push_back(vec![sign]);
        }
        self.line.push_back(vec![ACK]);
        self.orders.push((function, payload.clone()));
        if self.fault != Some(Fault::NoAnswerTo(function)) {
            self.obey(function, &payload);
        }
    }

    fn obey(&mut self, function: u8, payload: &[u8]) {
        match function {
            0x02 => {
                let mut answer = vec![0x0A, if self.role & 0x01 == 0 { 0x08 } else { 0x04 }, 29];
                let nodes = self.nodes.keys().copied().chain([self.own_node]);
                answer.extend(mask(nodes, 1, 29));
                answer.extend([7, 0]);
                self.answer(function, &answer);
            }
            0x03 => self.home = payload.to_vec(),
            0x05 => self.answer(function, &[self.role]),
            0x07 => {
                let mut answer = vec![1, 2, 0x00, 0x86, 0x00, 0x01, 0x00, 0x5A];
                answer.extend(mask(self.functions.iter().copied(), 1, 32));
                self.answer(function, &answer);
            }
            0x08 => {
                self.restarts += 1;
                // It forgets how long its numbers are.
                self.octets = 1;
                match self.comeback {
                    Comeback::Announced => {
                        self.line.push_back(Vec::new());
                        self.news(0x0A, &STARTED);
                    }
                    Comeback::Silent => {}
                    Comeback::Vanishes | Comeback::Leaves => self.hangs_up = true,
                }
            }
            0x09 => {
                let [major, minor, patch] = self.version;
                self.answer(function, &[0, major, minor, patch, 0, 0]);
            }
            0x0B => self.set(payload),
            0x13 => self.send(payload),
            0x15 => {
                let [major, minor, _] = self.version;
                let mut answer = format!("Z-Wave {major}.{minor:02}\0").into_bytes();
                answer.push(1);
                self.answer(function, &answer);
            }
            0x20 => {
                let mut answer = self.home_id.to_be_bytes().to_vec();
                if self.octets == 2 {
                    answer.push(0);
                }
                answer.push(self.own_node);
                self.answer(function, &answer);
            }
            JOIN => self.open_the_door(payload),
            LEAVE => {
                if let [kind, number] = *payload {
                    let is_open = kind & 0x0F == 1;
                    self.door = if is_open {
                        Door::Open {
                            function: LEAVE,
                            number,
                        }
                    } else {
                        Door::Closed
                    };
                    if number != 0 {
                        let status = if is_open { 1 } else { 6 };
                        self.news(LEAVE, &[number, status, 0, 0]);
                    }
                }
            }
            0x51 => {
                self.answer(function, &[1]);
                if let [_, number] = *payload {
                    self.news(function, &[number, 0]);
                }
            }
            0x61 => self.remove_for_good(payload),
            0x54 => {
                self.keeper = payload.first().copied().unwrap_or(0);
                self.role |= 0x10 | 0x04;
                self.answer(function, &[1]);
            }
            0x56 => self.answer(function, &[self.keeper]),
            _ => {}
        }
    }

    /// Remove a device that does not answer any more.
    fn remove_for_good(&mut self, payload: &[u8]) {
        let [node, number] = *payload else {
            return;
        };
        match self.nodes.get(&node) {
            // It is not on the list of those that do not answer.
            Some(Air::Free) | None => self.answer(0x61, &[0x08]),
            Some(Air::Noisy(_)) => {
                self.answer(0x61, &[0]);
                self.news(0x61, &[number, 2]);
            }
            Some(Air::Lost(0)) => {
                self.answer(0x61, &[0]);
                self.news(0x61, &[number, 0]);
            }
            Some(Air::Lost(_)) => {
                self.nodes.remove(&node);
                self.devices.remove(&node);
                self.answer(0x61, &[0]);
                self.news(0x61, &[number, 1]);
            }
        }
    }

    fn set(&mut self, payload: &[u8]) {
        match *payload {
            [0x01] => {
                // One bit for each, and since 7.19.1 at its right place.
                let first = u8::from(self.version >= [7, 19, 1]);
                let old = self
                    .settings
                    .iter()
                    .filter(|setting| setting.is_power_of_two());
                let mut answer = vec![0x01, old.fold(0, |bits, setting| bits | setting)];
                answer.extend(mask(self.settings.iter().copied(), first, 17));
                self.answer(0x0B, &answer);
            }
            // The region: Europe.
            [0x20] => self.answer(0x0B, &[0x20, 0]),
            [setting, value] => {
                if setting == 0x80 {
                    self.octets = value;
                }
                self.answer(0x0B, &[setting, 1]);
            }
            _ => {}
        }
    }

    fn send(&mut self, payload: &[u8]) {
        let [node, length, rest @ ..] = payload else {
            return;
        };
        let (command, tail) = rest.split_at(usize::from(*length).min(rest.len()));
        let [_options, number] = *tail else {
            return;
        };
        if let Some(Fault::IsFull(count)) = &mut self.fault {
            if use_up(count) {
                return self.answer(0x13, &[0]);
            }
        }
        self.answer(0x13, &[1]);
        if self.fault == Some(Fault::NoReport) {
            return;
        }
        let (status, time) = match self.nodes.get_mut(node) {
            Some(Air::Lost(count)) => (u8::from(use_up(count)), 40),
            Some(Air::Noisy(count)) => (if use_up(count) { 2 } else { 0 }, 0),
            Some(Air::Free) => (0, 2),
            None => (1, 40),
        };
        // It leaves only after it was told that nothing comes of it, or after it
        // has said so.
        let is_over = |device: &Device| device.keys.is_empty() && command == [0x00];
        if self.manner == Some(Manner::LeavesWithoutKeys)
            && self.devices.get(node).is_some_and(is_over)
        {
            self.nodes.insert(*node, Air::Lost(u32::MAX));
            return self.news(0x13, &[number, 1, 0, 40]);
        }
        let mut answers = Vec::new();
        if status == 0 {
            self.arrived.push((*node, command.to_vec()));
            let way = (*node, self.own_node, self.home_id);
            if let Some(device) = self.devices.get_mut(node) {
                answers = device.hear(command, way);
            }
        }
        if self.manner == Some(Manner::AnswersFirst) {
            for answer in std::mem::take(&mut answers) {
                self.say(*node, &answer);
            }
        }
        if self.is_slow {
            self.line.push_back(Vec::new());
        }
        let mut report = vec![number, status, 0, time];
        report.extend([0; 22]);
        self.news(0x13, &report);
        for answer in answers {
            self.say(*node, &answer);
        }
    }
}

/// A stick at a port of this computer.
#[derive(Debug)]
pub struct Stick {
    pub address: SocketAddr,
    world: Arc<Mutex<World>>,
    wake: Arc<Notify>,
}

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Stick {
    /// Plug it in.
    ///
    /// # Errors
    /// There is no free port.
    pub async fn new(world: World) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let world = Arc::new(Mutex::new(world));
        let wake = Arc::new(Notify::new());
        let (its_world, its_wake) = (world.clone(), wake.clone());
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                if lock(&its_world).plugged {
                    // One line at a time, as a serial port has it. That the home
                    // has ended it is no news.
                    let _ = serve(socket, &its_world, &its_wake).await;
                }
            }
        });
        Ok(Self {
            address,
            world,
            wake,
        })
    }

    /// Look at the world, or change it.
    pub fn with<T>(&self, what: impl FnOnce(&mut World) -> T) -> T {
        let result = what(&mut lock(&self.world));
        self.wake.notify_one();
        result
    }
}

async fn serve(mut socket: TcpStream, world: &Mutex<World>, wake: &Notify) -> std::io::Result<()> {
    socket.set_nodelay(true)?;
    {
        let mut world = lock(world);
        world.connections += 1;
        world.line.clear();
        if world.hangs_up {
            world.hangs_up = false;
            world.line.push_back(Vec::new());
            world.news(0x0A, &STARTED);
        }
    }
    let mut line = Vec::new();
    let mut octets = [0; 512];
    loop {
        loop {
            let (next, pause, ends) = {
                let mut world = lock(world);
                let next = world.line.pop_front().map(|mut frame| {
                    if let (Some(Fault::Garbles(count)), Some(0x01)) =
                        (&mut world.fault, frame.first())
                    {
                        if use_up(count) {
                            // The home does not take it, and it is said again.
                            let whole = frame.clone();
                            if let Some(last) = frame.last_mut() {
                                *last ^= 0xFF;
                            }
                            world.line.push_front(whole);
                        }
                    }
                    frame
                });
                let ends = !world.plugged || (world.hangs_up && next.is_none());
                if ends && world.comeback == Comeback::Leaves {
                    world.plugged = false;
                }
                (next, world.restart, ends)
            };
            if ends {
                return Ok(());
            }
            match next {
                // A pause before what takes its time.
                Some(frame) if frame.is_empty() => tokio::time::sleep(pause).await,
                Some(frame) => socket.write_all(&frame).await?,
                None => break,
            }
        }
        tokio::select! {
            count = socket.read(&mut octets) => match count? {
                0 => return Ok(()),
                count => line.extend_from_slice(&octets[..count]),
            },
            () = wake.notified() => {}
        }
        while let Some(frame) = take(&mut line) {
            lock(world).hear(frame);
        }
    }
}
