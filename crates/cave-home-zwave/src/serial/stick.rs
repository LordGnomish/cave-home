// SPDX-License-Identifier: Apache-2.0
//! A stick: what it is, what is in its network, and the commands from and to
//! the devices.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use cave_home_stick_port::Port;
use tokio::sync::mpsc;

use super::frame::{Kind, Message};
use crate::wire::numbers_of;

use super::talk::{Patience, SEND, StickError, Talk, Wants};

/// The orders and the news, "Serial API Command ID".
mod function {
    pub const ABOUT_THE_NETWORK: u8 = 0x02;
    pub const SAY_WHAT_THE_HOME_IS: u8 = 0x03;
    pub const COMMAND: u8 = 0x04;
    pub const ROLE: u8 = 0x05;
    pub const ABOUT_THE_STICK: u8 = 0x07;
    pub const RESTART: u8 = 0x08;
    pub const VERSION: u8 = 0x09;
    pub const STARTED: u8 = 0x0A;
    pub const SETTINGS: u8 = 0x0B;
    pub const LIBRARY: u8 = 0x15;
    pub const ADDRESS: u8 = 0x20;
    pub const SHOW_THE_WAY: u8 = 0x51;
    pub const NAME_THE_KEEPER: u8 = 0x54;
    pub const KEEPER: u8 = 0x56;
    pub const REMOVE: u8 = 0x61;
    pub const COMMAND_TO: u8 = 0xA8;
}

/// The settings behind [`function::SETTINGS`].
mod setting {
    pub const WHICH: u8 = 0x01;
    pub const LONG_REPORTS: u8 = 0x02;
    pub const NODE_NUMBERS: u8 = 0x80;
}

/// What the home tells the devices about itself: it always listens, is a
/// controller of the general kind, and understands Z-Wave Plus Info, Security 0
/// and 2, Transport Service, Supervision, CRC-16, Multi Command and Inclusion
/// Controller.
const HOME: [u8; 12] = [
    0x01, 0x01, 0x00, 8, 0x5E, 0x98, 0x9F, 0x55, 0x6C, 0x56, 0x8F, 0x74,
];

/// Acknowledged, by other devices if need be, and by new ways if those fail.
const BY_ALL_MEANS: u8 = 0x25;

/// How often a port is opened that is not there yet.
const OPENINGS: u32 = 10;
/// How often a command is sent that does not reach its device.
const ATTEMPTS: u32 = 3;
/// How often a command is sent that the air is too full for.
const ATTEMPTS_IN_NOISE: u32 = 5;

/// What is known about a stick when it has started.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StickInfo {
    /// The number of its network.
    pub home_id: u32,
    /// Its own number in that network.
    pub own_node: u8,
    /// The numbers of everything in the network, the stick as well.
    pub nodes: Vec<u8>,
    /// The version of its software, 7.0.0 and newer for the 700 and 800 series.
    pub version: (u8, u8, u8),
    /// Maker, type and product, as the maker has numbered them.
    pub product: (u16, u16, u16),
    /// Whether it may let devices into the network.
    pub is_primary: bool,
    /// The orders it knows.
    functions: Vec<u8>,
    /// The settings it knows.
    settings: Vec<u8>,
}

impl StickInfo {
    /// Whether it knows an order.
    #[must_use]
    pub fn knows(&self, function: u8) -> bool {
        self.functions.contains(&function)
    }
}

/// Whom a command was for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cast {
    /// The home alone.
    Single,
    /// Several.
    Multi,
    /// Everybody.
    Broad,
}

/// What a stick says of itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum News {
    /// A device has said something.
    Command {
        /// Its number.
        from: u8,
        /// Whom it was for.
        cast: Cast,
        /// Class, number and body.
        command: Vec<u8>,
    },
    /// It has started afresh, and has forgotten its settings: it has to be
    /// started again with [`Stick::start`].
    Restarted,
    /// Something else.
    Other(Message),
}

/// Whether a command has reached its device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// It has.
    Arrived,
    /// The device has not answered: it sleeps, or is out of reach.
    NoAnswer,
    /// It was not sent: there is too much going on in the air.
    NotSent,
}

/// What has become of a device that was to be removed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Removal {
    Done,
    /// It is there after all.
    Answers,
    /// The stick does not do it.
    Refused,
}

/// A stick that has started. The line to it ends with the last clone.
#[derive(Clone, Debug)]
pub struct Stick {
    talk: Talk,
    info: Arc<StickInfo>,
    patience: Patience,
    last_number: Arc<AtomicU32>,
}

/// The news of a stick. They end with the line.
#[derive(Debug)]
pub struct NewsOfStick(mpsc::Receiver<Message>);

impl NewsOfStick {
    /// The next one; `None` when the line has ended.
    pub async fn next(&mut self) -> Option<News> {
        loop {
            let message = self.0.recv().await?;
            match message.function {
                function::STARTED => return Some(News::Restarted),
                function::COMMAND | function::COMMAND_TO => {
                    // One that is cut off, or of another home, is none.
                    if let Some(command) = command(&message) {
                        return Some(command);
                    }
                }
                _ => return Some(News::Other(message)),
            }
        }
    }
}

/// A command from a device. What follows it says how strong the signal was.
fn command(message: &Message) -> Option<News> {
    /// Of another home, or not for this one.
    const FOREIGN: u8 = 0x40 | 0x80;
    let (status, rest) = message.payload.split_first()?;
    let rest = match message.function {
        // The number of the home comes first.
        function::COMMAND_TO => rest.get(1..)?,
        _ => rest,
    };
    let [from, length, rest @ ..] = rest else {
        return None;
    };
    let command = rest.get(..usize::from(*length))?;
    (status & FOREIGN == 0).then(|| News::Command {
        from: *from,
        cast: match status & 0x0C {
            0x08 => Cast::Multi,
            0x04 => Cast::Broad,
            _ => Cast::Single,
        },
        command: command.to_vec(),
    })
}

const fn ask(function: u8) -> (Message, Wants) {
    (Message::order(function, Vec::new()), Wants::Answer)
}

impl Stick {
    /// Open the port and start the stick, as node-zwave-js does it: ask what it
    /// is, tell it what the home is, let it start afresh, and read its network.
    ///
    /// # Errors
    /// There is no such port, or no Z-Wave stick at it.
    pub async fn start(port: &Port, patience: Patience) -> Result<(Self, NewsOfStick), StickError> {
        let line = port.open().await.map_err(|_| StickError::Gone)?;
        let (talk, news) = Talk::on(line, patience);
        let (functions, product) = about_the_stick(&talk).await?;
        let knows = |function| functions.contains(&function);
        let network = {
            let (message, wants) = ask(function::ABOUT_THE_NETWORK);
            Network::read(&talk.ask(message, wants).await?)?
        };
        let version = version(&talk, knows(function::VERSION)).await?;
        if knows(function::SAY_WHAT_THE_HOME_IS) {
            let home = Message::order(function::SAY_WHAT_THE_HOME_IS, HOME.to_vec());
            talk.ask(home, Wants::Nothing).await?;
        }
        // Older ones may not come back.
        let (talk, news) = match version {
            (7.., ..) => restart(port, patience, talk, news).await?,
            _ => (talk, news),
        };
        let settings = settings(&talk, version, knows(function::SETTINGS)).await?;
        let mut stick = Self {
            talk,
            info: Arc::new(StickInfo {
                home_id: 0,
                own_node: 0,
                nodes: network.nodes,
                version,
                product,
                is_primary: network.is_primary,
                functions,
                settings,
            }),
            patience,
            last_number: Arc::new(AtomicU32::new(0)),
        };
        // Numbers of one octet, whatever it had before.
        stick.set(setting::NODE_NUMBERS, 0x01).await?;
        let (message, wants) = ask(function::ADDRESS);
        let address = stick.talk.ask(message, wants).await?;
        let [a, b, c, d, own_node, ..] = *address else {
            return Err(StickError::Odd);
        };
        let info = Arc::make_mut(&mut stick.info);
        info.home_id = u32::from_be_bytes([a, b, c, d]);
        info.own_node = own_node;
        stick.set(setting::LONG_REPORTS, 0xFF).await?;
        stick.become_the_keeper().await?;
        Ok((stick, NewsOfStick(news)))
    }

    /// What it is, and what is in its network.
    #[must_use]
    pub fn info(&self) -> &StickInfo {
        &self.info
    }

    /// Change a setting, if it has it. That it refuses is no reason not to go on.
    async fn set(&self, setting: u8, value: u8) -> Result<(), StickError> {
        if self.info.settings.contains(&setting) {
            let order = Message::order(function::SETTINGS, vec![setting, value]);
            self.talk.ask(order, Wants::Answer).await?;
        }
        Ok(())
    }

    /// A network has one controller that keeps its list and gives out the
    /// numbers. In a new network, or if the one that did it is gone, it is this
    /// stick.
    async fn become_the_keeper(&self) -> Result<(), StickError> {
        /// This stick keeps the list, somebody gives out numbers, and there is
        /// no device yet.
        const KEEPS: u8 = 0x10;
        const HAS_SERVER: u8 = 0x04;
        const IS_EMPTY: u8 = 0x20;
        if !self.info.is_primary {
            return Ok(());
        }
        let (message, wants) = ask(function::ROLE);
        let role = self.talk.ask(message, wants).await?;
        let role = *role.first().ok_or(StickError::Odd)?;
        let (message, wants) = ask(function::KEEPER);
        let keeper = self.talk.ask(message, wants).await?;
        let keeper = *keeper.first().ok_or(StickError::Odd)?;
        let own = self.info.own_node;
        let nobody = role & IS_EMPTY != 0 && keeper == 0 && role & HAS_SERVER == 0;
        let is_gone = keeper != 0 && keeper != own && !self.info.nodes.contains(&keeper);
        if role & KEEPS == 0 && (nobody || is_gone) {
            // Itself, yes, by the shortest way, and giving out numbers. It does
            // not report on an order about itself.
            let number = self.number();
            let payload = vec![own, 0x01, BY_ALL_MEANS, 0x01, number];
            let order = Message::order(function::NAME_THE_KEEPER, payload);
            self.talk.ask(order, Wants::Answer).await?;
        }
        Ok(())
    }

    /// A number for a report; 0 means none.
    pub(crate) fn number(&self) -> u8 {
        let last = self.last_number.fetch_add(1, Ordering::Relaxed);
        u8::try_from(last % u32::from(u8::MAX)).unwrap_or(0) + 1
    }

    /// Give an order that is not answered. What comes of it is told as
    /// [`News::Other`].
    pub(crate) async fn order(&self, function: u8, payload: Vec<u8>) -> Result<(), StickError> {
        let order = Message::order(function, payload);
        self.talk.ask(order, Wants::Nothing).await.map(drop)
    }

    /// Tell a device how it reaches the home, "return route to the SUC", and
    /// say whether it knows.
    pub(crate) async fn show_the_way(&self, node: u8) -> Result<bool, StickError> {
        let number = self.number();
        let order = Message::order(function::SHOW_THE_WAY, vec![node, number]);
        match self.talk.ask(order, Wants::Report(number)).await {
            Ok(report) => Ok(matches!(*report, [_, 0, ..])),
            Err(StickError::Refused) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Take a device out of the network that does not answer any more.
    pub(crate) async fn remove(&self, node: u8) -> Result<Removal, StickError> {
        let number = self.number();
        let order = Message::order(function::REMOVE, vec![node, number]);
        let report = self.talk.ask(order, Wants::ReportAfterZero(number)).await;
        Ok(match report {
            Ok(report) => match *report {
                [_, 0, ..] => Removal::Answers,
                [_, 1, ..] => Removal::Done,
                _ => Removal::Refused,
            },
            Err(StickError::Refused) => Removal::Refused,
            Err(error) => return Err(error),
        })
    }

    /// Send a command to a device: class, number and body.
    ///
    /// # Errors
    /// The stick is gone or stuck, or the command is too long.
    pub async fn send(&self, node: u8, command: &[u8]) -> Result<Outcome, StickError> {
        let mut attempts = 1;
        let mut in_noise = 1;
        loop {
            let (outcome, was_sent) = self.send_once(node, command).await?;
            let counted = if was_sent {
                &mut attempts
            } else {
                &mut in_noise
            };
            let most = if was_sent {
                ATTEMPTS
            } else {
                ATTEMPTS_IN_NOISE
            };
            if outcome == Outcome::Arrived || *counted >= most {
                return Ok(outcome);
            }
            *counted += 1;
            if !was_sent {
                tokio::time::sleep(self.patience.again).await;
            }
        }
    }

    /// Send a command once, and say whether anything went through the air.
    async fn send_once(&self, node: u8, command: &[u8]) -> Result<(Outcome, bool), StickError> {
        let number = self.number();
        let length = u8::try_from(command.len()).map_err(|_| StickError::Refused)?;
        let mut payload = vec![node, length];
        payload.extend(command);
        payload.extend([BY_ALL_MEANS, number]);
        if payload.len() > Message::MOST {
            return Err(StickError::Refused);
        }
        let order = Message::order(SEND, payload);
        let report = match self.talk.ask(order, Wants::Report(number)).await {
            // It has no room for another command just now.
            Err(StickError::Refused) => return Ok((Outcome::NotSent, false)),
            report => report?,
        };
        Ok(match *report {
            [_, 0x00, ..] => (Outcome::Arrived, true),
            // Not acknowledged, no way there.
            [_, 0x01 | 0x04, ..] => (Outcome::NoAnswer, true),
            // It could not send, and has not tried for a moment.
            [_, 0x02, 0, 0, ..] => (Outcome::NotSent, false),
            [_, _, ..] => (Outcome::NotSent, true),
            _ => return Err(StickError::Odd),
        })
    }
}

/// What a stick says about its network.
struct Network {
    is_primary: bool,
    nodes: Vec<u8>,
}

impl Network {
    fn read(answer: &[u8]) -> Result<Self, StickError> {
        /// One bit for each of the 232 numbers.
        const NODES: u8 = 29;
        const IS_SECONDARY: u8 = 0x04;
        let [_, flags, length, rest @ ..] = answer else {
            return Err(StickError::Odd);
        };
        let nodes = rest
            .get(..usize::from(*length))
            .filter(|_| *length == NODES)
            .map(|mask| numbers_of(mask, 1));
        Ok(Self {
            is_primary: flags & IS_SECONDARY == 0,
            nodes: nodes.unwrap_or_default(),
        })
    }
}

/// The orders a stick knows, and its maker, type and product.
async fn about_the_stick(talk: &Talk) -> Result<(Vec<u8>, (u16, u16, u16)), StickError> {
    let (message, wants) = ask(function::ABOUT_THE_STICK);
    let answer = talk.ask(message, wants).await?;
    let Some((numbers, mask)) = answer.split_at_checked(8) else {
        return Err(StickError::Odd);
    };
    let pair = |at| u16::from_be_bytes([numbers[at], numbers[at + 1]]);
    Ok((numbers_of(mask, 1), (pair(2), pair(4), pair(6))))
}

/// The version of its software. The answer everybody has is "Z-Wave 7.19", for
/// people; newer ones have three numbers as well.
async fn version(talk: &Talk, has_numbers: bool) -> Result<(u8, u8, u8), StickError> {
    if has_numbers {
        let (message, wants) = ask(function::VERSION);
        let answer = talk.ask(message, wants).await?;
        return match *answer {
            [_, major, minor, patch, ..] => Ok((major, minor, patch)),
            _ => Err(StickError::Odd),
        };
    }
    let (message, wants) = ask(function::LIBRARY);
    let answer = talk.ask(message, wants).await?;
    let text = answer.split(|octet| *octet == 0).next().unwrap_or_default();
    let text = std::str::from_utf8(text).map_err(|_| StickError::Odd)?;
    let numbers = text.strip_prefix("Z-Wave ").ok_or(StickError::Odd)?;
    let mut numbers = numbers.trim().split('.').map(str::parse);
    match (numbers.next(), numbers.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => Ok((major, minor, 0)),
        _ => Err(StickError::Odd),
    }
}

/// The settings a stick has.
async fn settings(
    talk: &Talk,
    version: (u8, u8, u8),
    has_settings: bool,
) -> Result<Vec<u8>, StickError> {
    if !has_settings {
        return Ok(Vec::new());
    }
    let order = Message::order(function::SETTINGS, vec![setting::WHICH]);
    let answer = talk.ask(order, Wants::Answer).await?;
    match &*answer {
        // The first setting is number 1, but until 7.19.1 every bit stood one
        // place too high.
        [_, _, mask @ ..] if !mask.is_empty() => {
            let first = u8::from(version >= (7, 19, 1));
            Ok(numbers_of(mask, first))
        }
        // The old form: the numbers themselves are the bits.
        [_, bits] => Ok((0..8)
            .map(|place| 1 << place)
            .filter(|bit| bits & bit != 0)
            .collect()),
        _ => Err(StickError::Odd),
    }
}

type Connection = (Talk, mpsc::Receiver<Message>);

/// Let the stick start afresh and wait until it is there again. One that is a
/// USB device itself is pulled out and put in as far as the computer knows, so
/// the port has to be opened again.
async fn restart(
    port: &Port,
    patience: Patience,
    talk: Talk,
    mut news: mpsc::Receiver<Message>,
) -> Result<Connection, StickError> {
    let order = Message::order(function::RESTART, Vec::new());
    match talk.ask(order, Wants::Nothing).await {
        // It may be faster gone than it answers.
        Ok(_) | Err(StickError::Gone) => {}
        Err(error) => return Err(error),
    }
    let mut talk = talk;
    match tokio::time::timeout(patience.restart, has_started(&mut news)).await {
        Ok(true) => return Ok((talk, news)),
        Ok(false) => (talk, news) = open_again(port, patience).await?,
        Err(_) => {}
    }
    let started = tokio::time::timeout(patience.started, has_started(&mut news)).await;
    if started == Ok(true) {
        return Ok((talk, news));
    }
    // It may have said so while nobody listened. Whoever answers is there.
    for pause in [0, 2, 5, 10, 15] {
        tokio::time::sleep(patience.again * pause).await;
        let (message, wants) = ask(function::LIBRARY);
        if talk.ask(message, wants).await.is_ok() {
            return Ok((talk, news));
        }
        (talk, news) = open_again(port, patience).await?;
    }
    Err(StickError::Silent)
}

/// Wait until a stick says that it has started; `false` if the line ends.
async fn has_started(news: &mut mpsc::Receiver<Message>) -> bool {
    while let Some(message) = news.recv().await {
        if (message.kind, message.function) == (Kind::Request, function::STARTED) {
            return true;
        }
    }
    false
}

async fn open_again(port: &Port, patience: Patience) -> Result<Connection, StickError> {
    for _ in 0..OPENINGS {
        tokio::time::sleep(patience.again).await;
        if let Ok(line) = port.open().await {
            return Ok(Talk::on(line, patience));
        }
    }
    Err(StickError::Gone)
}
