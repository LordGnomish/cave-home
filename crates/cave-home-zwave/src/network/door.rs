// SPDX-License-Identifier: Apache-2.0
//! The door of the network: devices that join, that leave, and that are gone.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};
use tokio::time::{Instant, timeout_at};

use super::device::{SECURITY_2, Trouble};
use super::speak::arrived;
use super::{Device, Event, Inner, Kind, Network, NetworkError, State};
use crate::security::{Label, Pin};
use crate::serial::stick::Removal;
use crate::serial::{Message, StickError};

/// The orders for the door, "Add Node To Network" and "Remove Node From
/// Network", and the news that somebody would like to come in.
pub(super) const JOIN: u8 = 0x4A;
pub(super) const LEAVE: u8 = 0x4B;
const UPDATE: u8 = 0x49;

/// What an order for the door wants. With [`FAR`] the stick speaks as loudly as
/// it can and other devices pass it on.
mod wish {
    pub const ANY: u8 = 1;
    pub const STOP: u8 = 5;
    pub const THIS_ONE: u8 = 8;
    pub const LISTEN: u8 = 9;
    pub const FAR: u8 = 0x80 | 0x40;
    pub const NETWORK_WIDE: u8 = 0x40;
}

/// What the stick says about the door.
mod status {
    pub const READY: u8 = 1;
    pub const FOUND: u8 = 2;
    /// A device, or another controller: who it is.
    pub const WHO: [u8; 2] = [3, 4];
    /// It is in, as far as the radio is concerned. For somebody who leaves, some
    /// sticks say this instead of [`DONE`].
    pub const IN: u8 = 5;
    pub const DONE: u8 = 6;
    pub const FAILED: u8 = 7;
}

/// How often a device that is expected may try in vain.
const TRIES: u32 = 5;

/// How far it is, for the person at the device.
#[derive(Debug)]
pub enum Step {
    /// The button on the device can be pressed now.
    Open,
    /// A device has been found. It should stay where it is.
    Found,
    /// The device wants the first five digits of the number on its label. If
    /// none come, a lock is not used, and something else is, without anybody
    /// having looked which device it is.
    Number(oneshot::Sender<Pin>),
}

/// The person at the device: what they have said, and what they can be asked.
pub(super) struct Asked {
    label: Option<Label>,
    steps: Option<mpsc::UnboundedSender<Step>>,
}

impl Asked {
    pub(super) const fn label(&self) -> Option<Label> {
        self.label
    }

    /// The first five digits.
    pub(super) async fn pin(&self, patience: Duration) -> Option<Pin> {
        if let Some(label) = self.label {
            return Some(label.pin());
        }
        let (answer, pin) = oneshot::channel();
        self.steps.as_ref()?.send(Step::Number(answer)).ok()?;
        tokio::time::timeout(patience, pin).await.ok()?.ok()
    }

    fn tell(&self, step: Step) {
        if let Some(steps) = &self.steps {
            // Whoever watched may have gone.
            let _ = steps.send(step);
        }
    }

    /// Until the person does not watch any more.
    async fn is_gone(&self) {
        match &self.steps {
            Some(steps) => steps.closed().await,
            None => std::future::pending().await,
        }
    }
}

/// The door, held by one at a time. It listens to the bell until it is dropped.
struct Door {
    inner: Arc<Inner>,
    bell: mpsc::UnboundedReceiver<Message>,
    _held: OwnedMutexGuard<()>,
}

impl Drop for Door {
    fn drop(&mut self) {
        self.inner.state().bell = None;
    }
}

/// Who has come in or has gone.
#[derive(Default)]
struct Visitor {
    node: Option<u8>,
    about: Option<(Kind, Vec<u8>)>,
}

impl Network {
    /// Let one device in. `label` is the number on its label, if somebody has
    /// scanned or typed all of it. `steps` hears how far it is; if it is
    /// dropped before a device was found, the door is closed again.
    ///
    /// The device that is returned can be in [trouble](Device::trouble).
    ///
    /// # Errors
    /// No device has come, or it was lost on the way.
    pub async fn join(
        &self,
        label: Option<Label>,
        steps: mpsc::UnboundedSender<Step>,
    ) -> Result<Device, NetworkError> {
        let steps = Some(steps);
        let asked = Asked { label, steps };
        let inner = self.inner.clone();
        apart(async move {
            let door = inner.open_the_door().await?;
            inner.let_in(door, wish::ANY, &[], asked).await
        })
        .await
    }

    /// Let one device out, whichever says so itself. It returns its number, or
    /// `None` if it was none of this network: one that belongs to another is
    /// as new then, and can join.
    ///
    /// # Errors
    /// No device has come.
    pub async fn leave(
        &self,
        steps: mpsc::UnboundedSender<Step>,
    ) -> Result<Option<u8>, NetworkError> {
        let steps = Some(steps);
        let asked = Asked { label: None, steps };
        let inner = self.inner.clone();
        apart(async move {
            let door = inner.open_the_door().await?;
            inner.let_out(door, asked).await
        })
        .await
    }

    /// Remove a device that is broken or lost. One that still answers has to
    /// [leave](Self::leave), because it would go on as if it was in the network.
    ///
    /// # Errors
    /// There is no such device, or it answers.
    pub async fn forget(&self, node: u8) -> Result<(), NetworkError> {
        let inner = self.inner.clone();
        apart(async move {
            if !inner.state().devices.contains_key(&node) {
                return Err(NetworkError::NoDevice);
            }
            let door = inner.open_the_door().await?;
            let removed = inner.remove(node).await;
            let _ = inner.listen_for_expected().await;
            drop(door);
            removed
        })
        .await
    }

    /// Let the device with this label in as soon as it has power and asks for
    /// it, today or next month.
    ///
    /// # Errors
    /// It cannot be saved.
    pub async fn expect(&self, label: Label) -> Result<(), NetworkError> {
        let inner = self.inner.clone();
        apart(async move {
            inner.may_let_in()?;
            let add = |expected: &mut Vec<Label>| {
                if !expected.contains(&label) {
                    expected.push(label);
                }
            };
            inner.change_expected(add).await?;
            inner.state().in_vain.remove(&label);
            inner.listen_if_free().await
        })
        .await
    }

    /// Do not wait for a device any more.
    ///
    /// # Errors
    /// It cannot be saved.
    pub async fn expect_no_more(&self, label: Label) -> Result<(), NetworkError> {
        let inner = self.inner.clone();
        apart(async move {
            let remove = |expected: &mut Vec<Label>| expected.retain(|its| *its != label);
            inner.change_expected(remove).await?;
            inner.listen_if_free().await
        })
        .await
    }

    /// The labels of the devices that are expected.
    #[must_use]
    pub fn expected(&self) -> Vec<Label> {
        self.inner.state().network.expected.clone()
    }
}

/// Do something to its end, even if nobody waits for it any more: the door must
/// not stay open.
async fn apart<T: Send + 'static>(
    what: impl Future<Output = Result<T, NetworkError>> + Send + 'static,
) -> Result<T, NetworkError> {
    // If it does not come to its end, the program ends.
    let ended = tokio::spawn(what).await;
    ended.unwrap_or(Err(NetworkError::Stopped))
}

/// A device asks by itself whether it may come in. If it is expected, it may.
pub(super) fn somebody_asks(inner: &Arc<Inner>, message: &Message) {
    const WOULD_LIKE_TO_JOIN: u8 = 0x85;
    if message.function != UPDATE {
        return;
    }
    let [WOULD_LIKE_TO_JOIN, _, _, a, b, c, d, ..] = *message.payload else {
        return;
    };
    let label = inner.state().expected_as([a, b, c, d]);
    if let Some(label) = label {
        let inner = inner.clone();
        tokio::spawn(async move { inner.let_in_expected(label).await });
    }
}

impl State {
    /// The label of the device that asks with this number, if it is expected.
    fn expected_as(&self, asking: [u8; 4]) -> Option<Label> {
        let mut expected = self.network.expected.iter();
        let label = expected.find(|label| label.asking() == asking)?;
        let tries = self.in_vain.get(label).copied().unwrap_or_default();
        (tries < TRIES).then_some(*label)
    }
}

impl Inner {
    fn may_let_in(&self) -> Result<(), NetworkError> {
        if self.stick.info().is_primary {
            Ok(())
        } else {
            Err(NetworkError::NotTheKeeper)
        }
    }

    /// Hold the door. The stick does not listen for devices that are expected
    /// until [`Self::listen_for_expected`].
    async fn open_the_door(self: &Arc<Self>) -> Result<Door, NetworkError> {
        self.may_let_in()?;
        let held = self.door.clone().try_lock_owned();
        let held = held.map_err(|_| NetworkError::Busy)?;
        let (ring, bell) = mpsc::unbounded_channel();
        self.state().bell = Some(ring);
        let door = Door {
            inner: self.clone(),
            bell,
            _held: held,
        };
        self.stop(JOIN, 0).await?;
        Ok(door)
    }

    /// End what goes on at the door. With a number the stick says when it is
    /// done.
    async fn stop(&self, function: u8, number: u8) -> Result<(), StickError> {
        let order = vec![wish::STOP | wish::FAR, number];
        self.stick.order(function, order).await
    }

    /// Listen for the devices that are expected, if there are any.
    pub(super) async fn listen_for_expected(&self) -> Result<(), StickError> {
        let has_expected = !self.state().network.expected.is_empty();
        if has_expected && self.stick.info().is_primary {
            let order = vec![wish::LISTEN | wish::NETWORK_WIDE, 0];
            self.stick.order(JOIN, order).await?;
        }
        Ok(())
    }

    /// The same, or not to listen any more. While somebody has the door, they
    /// do it when they are done.
    async fn listen_if_free(&self) -> Result<(), NetworkError> {
        let Ok(_held) = self.door.try_lock() else {
            return Ok(());
        };
        if self.state().network.expected.is_empty() {
            self.stop(JOIN, 0).await?;
        }
        Ok(self.listen_for_expected().await?)
    }

    /// Let somebody in, give them their keys and write them down.
    async fn let_in(
        self: &Arc<Self>,
        mut door: Door,
        wish: u8,
        whom: &[u8],
        asked: Asked,
    ) -> Result<Device, NetworkError> {
        let joined = self
            .let_in_and_give_keys(&mut door, wish, whom, &asked)
            .await;
        if let (Ok(device), Some(label)) = (&joined, asked.label) {
            if device.trouble.is_none() && self.state().network.expected.contains(&label) {
                let remove = |expected: &mut Vec<Label>| expected.retain(|its| *its != label);
                // If this cannot be saved, one that is there is expected. It
                // does not ask any more.
                let _ = self.change_expected(remove).await;
            }
        }
        // Before anybody else has the door. If the stick is gone, whoever asks
        // it next hears that.
        let _ = self.listen_for_expected().await;
        drop(door);
        joined
    }

    async fn let_in_and_give_keys(
        &self,
        door: &mut Door,
        wish: u8,
        whom: &[u8],
        asked: &Asked,
    ) -> Result<Device, NetworkError> {
        let number = self.stick.number();
        let order = [&[wish | wish::FAR, number][..], whom].concat();
        self.stick.order(JOIN, order).await?;
        let mut visitor = Visitor::default();
        let came = door
            .wait(JOIN, &[number], asked, &mut visitor, status::IN)
            .await;
        // Also after a failure: nobody else may come in.
        let closing = self.stick.number();
        self.stop(JOIN, closing).await?;
        let nobody = Asked {
            label: None,
            steps: None,
        };
        visitor.node = None;
        // It may have come in at the last moment, and is told of with the first
        // number then.
        let numbers = [closing, number];
        let closed = door
            .wait(JOIN, &numbers, &nobody, &mut visitor, status::DONE)
            .await;
        self.stop(JOIN, 0).await?;
        let (node, (kind, classes)) = match (visitor.node, visitor.about) {
            (Some(node), Some(about)) if closed.is_ok() => (node, about),
            _ => return Err(came.err().unwrap_or(NetworkError::Lost)),
        };
        self.stick.show_the_way(node).await?;
        let mut device = Device {
            node,
            kind,
            classes,
            sealed: None,
            key: None,
            trouble: None,
        };
        if asked.label.is_some() && !device.knows(SECURITY_2) {
            // Whoever has such a label knows it, also if it does not say so.
            device.classes.push(SECURITY_2);
        }
        // What was known of an earlier one with the same number.
        self.state().devices.remove(&node);
        let ended = self.give_keys(&mut device, asked).await;
        if ended.is_err() {
            // It is in the network, and has perhaps a part of its keys.
            device.trouble = Some(Trouble::NoKey);
        }
        self.state().devices.insert(node, device.clone());
        self.save_devices().await?;
        ended.map(|()| device)
    }

    /// Let in a device that has asked for it.
    async fn let_in_expected(self: Arc<Self>, label: Label) {
        let joined = async {
            let door = self.open_the_door().await?;
            let whom = [label.asking(), label.answering()].concat();
            let asked = Asked {
                label: Some(label),
                steps: None,
            };
            self.let_in(door, wish::THIS_ONE, &whom, asked).await
        };
        let event = match joined.await {
            // Somebody else is at the door. It asks again.
            Err(NetworkError::Busy) => return,
            Ok(device) if device.trouble.is_none() => Event::Joined(device),
            Ok(device) => {
                *self.state().in_vain.entry(label).or_default() += 1;
                // It leaves by itself then, and asks again.
                match self.remove(device.node).await {
                    Ok(()) => Event::NotJoined(NetworkError::NotUsed(
                        device.trouble.unwrap_or(Trouble::NoKey),
                    )),
                    Err(_) => Event::Joined(device),
                }
            }
            Err(error) => Event::NotJoined(error),
        };
        self.announce(event);
    }

    async fn let_out(
        self: &Arc<Self>,
        mut door: Door,
        asked: Asked,
    ) -> Result<Option<u8>, NetworkError> {
        let number = self.stick.number();
        let order = vec![wish::ANY | wish::FAR, number];
        self.stick.order(LEAVE, order).await?;
        let mut visitor = Visitor::default();
        let gone = door
            .wait(LEAVE, &[number], &asked, &mut visitor, status::DONE)
            .await;
        self.stop(LEAVE, 0).await?;
        // Whoever has said its number is out, whatever came after it.
        let node = visitor.node;
        if let Some(node) = node {
            self.is_gone(node).await?;
        }
        let _ = self.listen_for_expected().await;
        drop(door);
        if node.is_none() {
            gone?;
        }
        Ok(node)
    }

    /// Remove a device that does not answer.
    async fn remove(&self, node: u8) -> Result<(), NetworkError> {
        /// "No Operation": who is there acknowledges it.
        const ARE_YOU_THERE: [u8; 1] = [0x00];
        match arrived(self.stick.send(node, &ARE_YOU_THERE).await) {
            Err(NetworkError::NoAnswer) => {}
            Ok(()) => return Err(NetworkError::Answers),
            Err(error) => return Err(error),
        }
        match self.stick.remove(node).await? {
            Removal::Done => self.is_gone(node).await,
            Removal::Answers => Err(NetworkError::Answers),
            Removal::Refused => Err(NetworkError::NotRemoved),
        }
    }

    /// Forget a device that is not in the network any more.
    async fn is_gone(&self, node: u8) -> Result<(), NetworkError> {
        {
            let mut state = self.state();
            state.begin_anew(node);
            if state.devices.remove(&node).is_none() {
                return Ok(());
            }
        }
        self.save_devices().await
    }
}

impl Door {
    /// Wait until the stick says `end` in a matter with one of these numbers.
    async fn wait(
        &mut self,
        function: u8,
        numbers: &[u8],
        asked: &Asked,
        visitor: &mut Visitor,
        end: u8,
    ) -> Result<(), NetworkError> {
        let waits = self.inner.waits;
        let mut until = Instant::now() + waits.button;
        let mut is_found = end == status::DONE && function == JOIN;
        if is_found {
            until = Instant::now() + waits.found;
        }
        loop {
            let message = tokio::select! {
                message = timeout_at(until, self.bell.recv()) => message,
                () = asked.is_gone(), if !is_found => return Err(NetworkError::Stopped),
            };
            let message = match message {
                Ok(Some(message)) => message,
                Ok(None) => return Err(StickError::Gone.into()),
                Err(_) if is_found => return Err(NetworkError::Lost),
                Err(_) => return Err(NetworkError::Nobody),
            };
            let [its, status, rest @ ..] = &*message.payload else {
                continue;
            };
            if message.function != function || !numbers.contains(its) {
                continue;
            }
            match *status {
                status::READY => asked.tell(Step::Open),
                status::FAILED => return Err(NetworkError::Lost),
                status::FOUND => {
                    is_found = true;
                    asked.tell(Step::Found);
                }
                status if status::WHO.contains(&status) => {
                    is_found = true;
                    visitor.node = rest.first().copied().filter(|node| *node != 0);
                    visitor.about = about(rest);
                }
                _ => {}
            }
            let ends_early = function == LEAVE && *status == status::IN;
            if *status == end || ends_early {
                if function == JOIN && end == status::DONE {
                    visitor.node = rest.first().copied().filter(|node| *node != 0);
                }
                return Ok(());
            }
            if is_found {
                until = Instant::now() + waits.found;
            }
        }
    }
}

/// Who somebody is: number, length, the three parts of its kind, and what it
/// knows, up to the mark behind which stands what it controls.
fn about(rest: &[u8]) -> Option<(Kind, Vec<u8>)> {
    const MARK: u8 = 0xEF;
    let [_, length, rest @ ..] = rest else {
        return None;
    };
    let [basic, generic, specific, classes @ ..] = rest.get(..usize::from(*length))? else {
        return None;
    };
    let kind = Kind {
        basic: *basic,
        generic: *generic,
        specific: *specific,
    };
    let classes = classes.iter().copied();
    Some((kind, classes.take_while(|class| *class != MARK).collect()))
}
