// SPDX-License-Identifier: Apache-2.0
//! What is said to the devices and what they say, with their keys.

use std::sync::{Arc, Weak};
use std::time::Instant;

use tokio::sync::oneshot;
use tokio::time::timeout;

use super::{Event, Inner, NetworkError, With, ZeroKey, door, is_about_the_door};
use crate::security::two::{self, Level, Unread};
use crate::security::{Class, zero};
use crate::serial::stick::NewsOfStick;
use crate::serial::{Cast, News, Outcome, StickError};

/// Something that a device has said.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Heard {
    /// The key it was said with.
    pub level: Option<Level>,
    pub command: Vec<u8>,
}

impl Heard {
    /// Instead of a command: a device has said something with a key that the
    /// home does not have.
    pub const OTHER_KEY: [u8; 2] = [two::SECURITY_2, 0xFF];
}

/// Somebody who waits for a command.
pub(super) struct Waiter {
    pub node: u8,
    pub class: u8,
    /// The numbers of the commands. One is enough.
    pub commands: Vec<u8>,
    /// Whether it counts only if it was said with a key.
    pub is_sealed: bool,
    pub reply: oneshot::Sender<Heard>,
}

impl Waiter {
    pub fn wants(&self, heard: &Heard) -> bool {
        let [class, number, ..] = *heard.command else {
            return false;
        };
        let is_it = self.class == class && self.commands.contains(&number);
        is_it && (heard.level.is_some() || !self.is_sealed)
    }
}

/// Take the news of the stick until the line ends or the network is gone.
pub(super) async fn listen(network: Weak<Inner>, mut news: NewsOfStick) {
    while let Some(news) = news.next().await {
        let Some(inner) = network.upgrade() else {
            return;
        };
        if is_about_the_door(&news) {
            if let (News::Other(message), Some(bell)) = (news, &inner.state().bell) {
                // Whoever has opened the door may have gone.
                let _ = bell.send(message);
            }
            continue;
        }
        match news {
            News::Command {
                from,
                cast,
                command,
            } => inner.hear(from, cast, command),
            News::Restarted => inner.announce(Event::Restarted),
            News::Other(message) => door::somebody_asks(&inner, &message),
        }
    }
    // Nobody has to wait for something that cannot come any more.
    if let Some(inner) = network.upgrade() {
        let mut state = inner.state();
        state.tell = None;
        state.bell = None;
        state.waiting.clear();
    }
}

impl Inner {
    pub(super) fn announce(&self, event: Event) {
        self.state().announce(event);
    }

    /// A device has said something, for itself or in its envelope.
    fn hear(self: &Arc<Self>, node: u8, cast: Cast, command: Vec<u8>) {
        let now = Instant::now();
        match *command {
            [two::SECURITY_2, number, ..] => match number {
                two::NONCE_GET => self.give_a_beginning(node, Some(&command)),
                two::NONCE_REPORT => self.take_a_beginning(node, command),
                // What is said to a group is said to each one as well.
                two::MESSAGE if cast == Cast::Single => self.open(node, &command, now),
                two::MESSAGE => {}
                _ => self.heard(node, None, command),
            },
            [zero::SECURITY_0, number, ..] => match number {
                zero::NONCE_GET => self.give_a_number(node, now),
                zero::MESSAGE | zero::MESSAGE_AND_GET => {
                    self.open_old(node, &command, now);
                    if number == zero::MESSAGE_AND_GET {
                        self.give_a_number(node, now);
                    }
                }
                _ => self.heard(node, None, command),
            },
            _ => self.heard(node, None, command),
        }
    }

    /// A command that is read: for whoever waits for it, or for everybody.
    fn heard(&self, node: u8, level: Option<Level>, command: Vec<u8>) {
        let mut state = self.state();
        let Some(Heard { command, .. }) = state.hand_over(node, Heard { level, command }) else {
            return;
        };
        let Some(device) = state.devices.get(&node) else {
            return;
        };
        let key = match level {
            None => None,
            Some(Level::Of(class)) => Some(class),
            Some(Level::Joining) => return,
        };
        let class = command.first().copied().unwrap_or_default();
        let is_from_it = key.is_some() || !device.needs_key_for(class);
        if device.trouble.is_none() && is_from_it {
            state.announce(Event::Command { node, key, command });
        }
    }

    /// Send something that is no answer to anybody here. It holds up nothing.
    fn send_apart(self: &Arc<Self>, node: u8, command: Option<Vec<u8>>) {
        let Some(command) = command else {
            return;
        };
        let stick = self.stick.clone();
        tokio::spawn(async move {
            // If it is lost, the device asks once more.
            let _ = stick.send(node, &command).await;
        });
    }

    fn give_a_beginning(self: &Arc<Self>, node: u8, question: Option<&[u8]>) {
        let beginning = self.state().beginning(node, question);
        self.send_apart(node, beginning);
    }

    fn give_a_number(self: &Arc<Self>, node: u8, now: Instant) {
        let number = self.state().number(node, now);
        self.send_apart(node, number);
    }

    fn take_a_beginning(&self, node: u8, command: Vec<u8>) {
        let mut state = self.state();
        if state.take_beginning(node, &command) {
            let level = None;
            state.hand_over(node, Heard { level, command });
        }
    }

    fn open(self: &Arc<Self>, node: u8, command: &[u8], now: Instant) {
        let way = self.way_from(node);
        let Some(read) = self.state().open(way, command, now) else {
            return;
        };
        match read {
            Ok((level, command)) => self.heard(node, Some(level), command),
            Err(Unread::Again | Unread::Damaged) => {}
            Err(error) => {
                if error == Unread::OtherKey {
                    let command = Heard::OTHER_KEY.to_vec();
                    let level = None;
                    self.state().hand_over(node, Heard { level, command });
                }
                self.give_a_beginning(node, None);
            }
        }
    }

    fn open_old(&self, node: u8, command: &[u8], now: Instant) {
        let way = self.way_from(node);
        let read = self.state().open_old(way, command, now);
        if let Some(command) = read {
            self.heard(node, Some(Level::Of(Class::Legacy)), command);
        }
    }

    /// Say something to a device, and wait for the command `wants`, class and
    /// number, if there is one.
    pub(super) async fn say(
        &self,
        node: u8,
        with: With,
        command: &[u8],
        wants: Option<(u8, u8)>,
    ) -> Result<Option<Vec<u8>>, NetworkError> {
        let is_sealed = !matches!(with, With::Nothing);
        let answer =
            wants.map(|(class, number)| self.state().wait_for(node, class, &[number], is_sealed));
        match with {
            With::Nothing => arrived(self.stick.send(node, command).await)?,
            With::Zero(key) => {
                let lane = self.lane(node);
                let _lane = lane.lock().await;
                self.say_old(node, key, command).await?;
            }
            With::Two(level) => {
                let lane = self.lane(node);
                let _lane = lane.lock().await;
                return self
                    .say_until_understood(node, level, command, answer)
                    .await;
            }
        }
        let Some(answer) = answer else {
            return Ok(None);
        };
        let heard = timeout(self.waits.answer, answer).await;
        Ok(heard.ok().and_then(Result::ok).map(|heard| heard.command))
    }

    fn lane(&self, node: u8) -> Arc<tokio::sync::Mutex<()>> {
        let mut lanes = self
            .lanes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        lanes.entry(node).or_default().clone()
    }

    /// Say something with Security 0: ask for a number, and use it.
    async fn say_old(&self, node: u8, key: ZeroKey, plain: &[u8]) -> Result<(), NetworkError> {
        let number = self
            .state()
            .wait_for(node, zero::SECURITY_0, &[zero::NONCE_REPORT], false);
        let question = [zero::SECURITY_0, zero::NONCE_GET];
        arrived(self.stick.send(node, &question).await)?;
        let heard = timeout(self.waits.nonce, number).await;
        let heard = heard.ok().and_then(Result::ok);
        let half = heard.and_then(|heard| zero::reported(&heard.command));
        let half = half.ok_or(NetworkError::NoAnswer)?;
        let cloak = self.state().cloak(key);
        let sealed = cloak.seal(self.way_to(node), half, plain)?;
        arrived(self.stick.send(node, &sealed).await)
    }

    /// Say something with Security 2. If the device has lost count, it says so,
    /// and hears it once more.
    async fn say_until_understood(
        &self,
        node: u8,
        level: Level,
        plain: &[u8],
        answer: Option<oneshot::Receiver<Heard>>,
    ) -> Result<Option<Vec<u8>>, NetworkError> {
        const TRIES: u32 = 2;
        let wants_answer = answer.is_some();
        let mut answer = std::pin::pin!(async {
            match answer {
                Some(answer) => answer.await.ok(),
                None => std::future::pending().await,
            }
        });
        for _ in 0..TRIES {
            let doubt = self.say_new(node, level, plain).await?;
            let patience = if wants_answer {
                self.waits.answer
            } else {
                self.waits.doubt
            };
            tokio::select! {
                biased;
                heard = &mut answer => return Ok(heard.map(|heard| heard.command)),
                Ok(_) = doubt => {}
                () = tokio::time::sleep(patience) => {
                    return if wants_answer { Err(NetworkError::NoAnswer) } else { Ok(None) };
                }
            }
        }
        Err(NetworkError::NoAnswer)
    }

    /// Say something with Security 2, once. What comes back ends when the
    /// device says that it has not understood.
    pub(super) async fn say_new(
        &self,
        node: u8,
        level: Level,
        plain: &[u8],
    ) -> Result<oneshot::Receiver<Heard>, NetworkError> {
        let report = |inner: &Self| {
            inner
                .state()
                .wait_for(node, two::SECURITY_2, &[two::NONCE_REPORT], false)
        };
        let question = self.state().question(node, level)?;
        if let Some(question) = question {
            let beginning = report(self);
            arrived(self.stick.send(node, &question).await)?;
            let heard = timeout(self.waits.nonce, beginning).await;
            heard
                .ok()
                .and_then(Result::ok)
                .ok_or(NetworkError::NoAnswer)?;
        }
        let doubt = report(self);
        let sealed = self.state().seal(self.way_to(node), level, plain)?;
        arrived(self.stick.send(node, &sealed).await)?;
        Ok(doubt)
    }
}

/// Whether a command has reached its device, as an error if not.
pub(super) fn arrived(outcome: Result<Outcome, StickError>) -> Result<(), NetworkError> {
    match outcome? {
        Outcome::Arrived => Ok(()),
        Outcome::NoAnswer | Outcome::NotSent => Err(NetworkError::NoAnswer),
    }
}
