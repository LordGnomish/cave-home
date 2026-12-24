// SPDX-License-Identifier: Apache-2.0
//! Messages to devices, their answers, and the wait for those that sleep.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::sync::atomic::Ordering;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout, timeout_at};

use super::abilities::LOCK;
use super::device::NOWHERE;
use super::interview::KEEP_ALIVE;
use super::{Eui64, HOME_AUTOMATION, HUB_ENDPOINT, Inner, MeshError, MeshEvent, Question, zdo};
use crate::ezsp::ncp::{ApsFrame, Ncp, Status, aps_option};
use crate::zcl::data_type::AttributeValue;
use crate::zcl::foundation::{ReadAttributes, ReadAttributesResponse, WriteAttributes};
#[cfg(feature = "home")]
use crate::zcl::frame::FrameType;
use crate::zcl::frame::ZclFrame;

/// How often a device that is awake is asked, and how often it is told to do
/// something: somebody is waiting for that. The stick itself sends each message
/// up to three times.
const TRIES: u32 = 3;
const ORDER_TRIES: u32 = 2;
const BETWEEN_TRIES: Duration = Duration::from_millis(500);

/// How long the stick may take to say what has become of a message. It repeats
/// it three times itself, and keeps it for a sleeping device.
const DELIVERY: Duration = Duration::from_secs(40);

/// How long a stick without room for a message is asked again, and how often.
const NO_ROOM: Duration = Duration::from_millis(50);
const NO_ROOM_TRIES: u32 = 200;

/// Who waits for a message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Urgency {
    /// Somebody who wants a device to do something, now or not at all.
    Order,
    /// Somebody who wants to know something.
    Wish,
    /// The hub, to find out what a device is or how it is.
    Question,
    /// The hub, to find out whether a device is there. It is asked once, and
    /// again some other time.
    Look,
}

impl Urgency {
    const fn tries(self) -> u32 {
        match self {
            Self::Order => ORDER_TRIES,
            Self::Wish | Self::Question => TRIES,
            Self::Look => 1,
        }
    }
}

/// A message for one device, without its sequence number.
pub struct Letter<'a> {
    pub endpoint: u8,
    pub profile: u16,
    pub cluster: u16,
    /// Writes the message with its sequence number, and with the short
    /// address of the device: some have that in them.
    pub message: &'a (dyn Fn(u8, u16) -> Vec<u8> + Send + Sync),
}

impl Letter<'_> {
    const fn is_for_a_lock(&self) -> bool {
        self.profile != 0 && self.cluster == LOCK
    }
}

/// Somebody who waits for an answer that is told by `key`. However the wait
/// ends, also if whoever asked is gone, the key is free again afterwards.
struct Waiting<'a, K: Eq + Hash + Copy, T> {
    all: &'a Mutex<HashMap<K, oneshot::Sender<T>>>,
    key: K,
    answer: oneshot::Receiver<T>,
}

impl<'a, K: Eq + Hash + Copy, T> Waiting<'a, K, T> {
    /// `None` if somebody waits with this key already.
    fn new(all: &'a Mutex<HashMap<K, oneshot::Sender<T>>>, key: K) -> Option<Self> {
        let (sender, answer) = oneshot::channel();
        match all.lock().entry(key) {
            Entry::Occupied(_) => return None,
            Entry::Vacant(place) => place.insert(sender),
        };
        Some(Self { all, key, answer })
    }
}

impl<K: Eq + Hash + Copy, T> Drop for Waiting<'_, K, T> {
    fn drop(&mut self) {
        // After the answer somebody else may have the key.
        self.answer.close();
        self.all
            .lock()
            .retain(|key, sender| *key != self.key || !sender.is_closed());
    }
}

impl Inner {
    pub fn next_sequence(&self) -> u8 {
        self.sequence.fetch_add(1, Ordering::Relaxed)
    }

    /// A sequence number that no open question of this kind has, and the place
    /// where the answer arrives if one is expected. There are 256 of them, and
    /// two questions with the same one could not tell their answers apart.
    async fn free_sequence(
        &self,
        question: impl Fn(u8) -> Option<Question>,
    ) -> (u8, Option<Waiting<'_, Question, Vec<u8>>>) {
        loop {
            for _ in 0..=u8::MAX {
                let sequence = self.next_sequence();
                let Some(question) = question(sequence) else {
                    return (sequence, None);
                };
                if let Some(waiting) = Waiting::new(&self.questions, question) {
                    return (sequence, Some(waiting));
                }
            }
            sleep(NO_ROOM).await;
        }
    }

    /// A tag that no message on its way has, below `tags`.
    async fn free_tag(&self, tags: u16) -> Waiting<'_, u16, bool> {
        loop {
            for _ in 0..=u8::MAX {
                let tag = self.tag.fetch_add(1, Ordering::Relaxed) & tags;
                if let Some(waiting) = Waiting::new(&self.sent, tag) {
                    return waiting;
                }
            }
            sleep(NO_ROOM).await;
        }
    }

    /// Send to one short address, and wait until the message has arrived.
    async fn deliver(
        &self,
        ncp: &Ncp,
        short: u16,
        letter: &Letter<'_>,
        message: &[u8],
        urgency: Urgency,
    ) -> bool {
        let (sleepy, available) = self.with(|state| {
            let address = state.shorts.get(&short);
            let known = address.and_then(|address| state.devices.get(address));
            known.map_or((false, false), |known| {
                (known.device.is_sleepy(), known.available)
            })
        });
        let places = match urgency {
            _ if sleepy => &self.lanes.sleepers,
            Urgency::Order | Urgency::Wish if available => &self.lanes.orders,
            Urgency::Order | Urgency::Wish => &self.lanes.orders_to_silent,
            Urgency::Question => &self.lanes.questions,
            Urgency::Look => &self.lanes.looks,
        };
        let aps = ApsFrame {
            profile: letter.profile,
            cluster: letter.cluster,
            source_endpoint: if letter.profile == 0 { 0 } else { HUB_ENDPOINT },
            destination_endpoint: letter.endpoint,
            options: aps_option::RETRY
                | aps_option::ENABLE_ROUTE_DISCOVERY
                | if letter.is_for_a_lock() || letter.cluster == KEEP_ALIVE {
                    // With the key that the hub shares with this device.
                    aps_option::ENCRYPTION
                } else {
                    0
                },
        };
        let Ok(_place) = places.acquire().await else {
            return false;
        };
        for _ in 0..NO_ROOM_TRIES {
            let mut arrived = self.free_tag(ncp.tags()).await;
            let taken = ncp.send_unicast(short, aps, arrived.key, message).await;
            if matches!(taken, Ok(Status::Ok)) {
                let arrived = timeout(DELIVERY, &mut arrived.answer).await;
                return matches!(arrived, Ok(Ok(true)));
            }
            drop(arrived);
            if !matches!(taken, Ok(Status::Busy)) {
                return false;
            }
            sleep(NO_ROOM).await;
        }
        false
    }

    /// Send `letter` to a device until it has arrived, and return what
    /// `answer` makes of that. A device that is awake is tried a few times. One
    /// that sleeps is tried whenever it says something, for as long as the
    /// settings allow.
    async fn try_until<T, F>(
        &self,
        address: Eui64,
        letter: &Letter<'_>,
        urgency: Urgency,
        question: impl Fn(u16, u8) -> Option<Question> + Send + Sync,
        answer: F,
    ) -> Result<T, MeshError>
    where
        F: Fn(Vec<u8>) -> Option<T> + Send + Sync,
    {
        // Until this is over it is to stay awake, if it asks (Check-in).
        let _wanted = self.with_known(address, |known| known.wanted.clone());
        let deadline = Instant::now() + self.config.timing.sleeper_patience;
        let patient = urgency != Urgency::Order;
        let mut tries = 0;
        // How often the message has arrived and nothing came back.
        let mut silences = 0;
        loop {
            let (short, sleepy, awake) = self
                .with_known(address, |known| {
                    let device = &known.device;
                    (device.short, device.is_sleepy(), known.awake.clone())
                })
                .ok_or(MeshError::NoDevice)?;
            // From here on nothing it says is missed.
            let speaks = awake.notified();
            tokio::pin!(speaks);
            speaks.as_mut().enable();

            let ncp = self.ncp.borrow().clone();
            if short == NOWHERE {
                // Until it says where it is, there is no way to it.
                if !(sleepy && patient) {
                    return Err(MeshError::NoAnswer);
                }
            } else if let Some(ncp) = ncp {
                let (sequence, asked) = self
                    .free_sequence(|sequence| question(short, sequence))
                    .await;
                let message = (letter.message)(sequence, short);
                let heard = |heard| self.with_known(address, |known| known.heard = heard);
                if !sleepy {
                    // Whoever waits here can go at any moment. Unless it
                    // arrives, it is asked at the next look whether the device
                    // is there.
                    heard(None);
                }
                let arrived = self.deliver(&ncp, short, letter, &message, urgency).await;
                if arrived && !sleepy {
                    // The device itself has confirmed it.
                    heard(Some(Instant::now()));
                }
                let outcome = match asked {
                    None => arrived.then(Vec::new),
                    Some(mut asked) if arrived => {
                        let time = self.config.timing.answer;
                        timeout(time, &mut asked.answer)
                            .await
                            .ok()
                            .and_then(Result::ok)
                    }
                    // The answer says as well that it has arrived.
                    Some(mut asked) => asked.answer.try_recv().ok(),
                };
                if let Some(outcome) = outcome {
                    // What it has said is its answer, also if that is no.
                    return answer(outcome).ok_or(MeshError::Refused);
                }
                if arrived {
                    silences += 1;
                    let is_enough = letter.is_for_a_lock() && urgency == Urgency::Order;
                    if silences == TRIES || is_enough {
                        return Err(MeshError::NoReply);
                    }
                    // It was awake just now.
                    sleep(BETWEEN_TRIES).await;
                    continue;
                }
            } else if !(sleepy && patient) {
                return Err(MeshError::NotReady);
            }
            tries += 1;
            if sleepy && patient {
                let spoken = timeout_at(deadline, speaks).await;
                spoken.map_err(|_| MeshError::NoAnswer)?;
            } else if tries < urgency.tries() {
                sleep(BETWEEN_TRIES).await;
            } else {
                self.with(|state| state.set_available(address, false));
                return Err(MeshError::NoAnswer);
            }
        }
    }

    /// Ask a device about itself.
    pub async fn ask_zdo<T>(
        &self,
        address: Eui64,
        cluster: u16,
        urgency: Urgency,
        message: &(dyn Fn(u8, u16) -> Vec<u8> + Send + Sync),
        answer: impl Fn(&[u8]) -> Option<T> + Send + Sync,
    ) -> Result<T, MeshError> {
        let letter = Letter {
            endpoint: 0,
            profile: 0,
            cluster,
            message,
        };
        let question = |short, sequence| Some(Question::Zdo { short, sequence });
        let answer = |bytes: Vec<u8>| answer(&bytes);
        self.try_until(address, &letter, urgency, question, answer)
            .await
    }

    /// Ask a cluster of a device, with a command of the foundation.
    pub async fn ask_zcl<T>(
        &self,
        (address, endpoint, cluster): (Eui64, u8, u16),
        urgency: Urgency,
        command: u8,
        payload: &[u8],
        answer: impl Fn(&ZclFrame) -> Option<T> + Send + Sync,
    ) -> Result<T, MeshError> {
        let message =
            |sequence, _: u16| ZclFrame::profile_wide(sequence, command, payload.to_vec()).encode();
        let letter = Letter {
            endpoint,
            profile: self.profile(address, endpoint),
            cluster,
            message: &message,
        };
        let question = |_, sequence| {
            Some(Question::Zcl {
                address,
                cluster,
                sequence,
            })
        };
        self.try_until(address, &letter, urgency, question, |bytes| {
            answer(&ZclFrame::decode(&bytes).ok()?)
        })
        .await
    }

    pub async fn read(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        attributes: &[u16],
        urgency: Urgency,
    ) -> Result<Vec<(u16, AttributeValue)>, MeshError> {
        let ids = attributes.to_vec();
        let payload = ReadAttributes { ids }.encode();
        let values = self
            .ask_zcl(
                (address, endpoint, cluster),
                urgency,
                0x00,
                &payload,
                |frame| {
                    let read = ReadAttributesResponse::decode(&frame.payload).ok()?;
                    (frame.command_id == 0x01).then_some(read.records)
                },
            )
            .await?;
        let values: Vec<_> = values
            .into_iter()
            .filter_map(|record| Some((record.id, record.value?)))
            .collect();
        self.tell_values(address, endpoint, cluster, &values);
        Ok(values)
    }

    pub fn tell_values(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        values: &[(u16, AttributeValue)],
    ) {
        self.with(|state| {
            if !state.devices.contains_key(&address) {
                // It has been removed meanwhile.
                return;
            }
            for (attribute, value) in values {
                state.tell(&MeshEvent::Value {
                    address,
                    endpoint,
                    cluster,
                    attribute: *attribute,
                    value: value.clone(),
                });
            }
        });
    }

    /// Send a command, and wait for the answer of the cluster: a command with the
    /// same number, and a status in it. A device that does not know the command
    /// says so with a Default Response.
    #[cfg(feature = "home")]
    pub async fn order(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        command: u8,
        payload: &[u8],
    ) -> Result<(), MeshError> {
        let turn = self.with_known(address, |known| {
            let turn = known.turns.entry(endpoint).or_default();
            turn.clone()
        });
        // As for a command.
        let turn = turn.ok_or(MeshError::NoDevice)?;
        let _turn = turn.lock().await;
        let message = |sequence, _: u16| {
            ZclFrame::cluster_specific(sequence, command, payload.to_vec()).encode()
        };
        let letter = Letter {
            endpoint,
            profile: self.profile(address, endpoint),
            cluster,
            message: &message,
        };
        let question = |_, sequence| {
            Some(Question::Zcl {
                address,
                cluster,
                sequence,
            })
        };
        let answer = |bytes: Vec<u8>| {
            let frame = ZclFrame::decode(&bytes).ok()?;
            let status = match frame.control.frame_type {
                FrameType::ClusterSpecific if frame.command_id == command => frame.payload.first(),
                // The command it is about, and the status.
                FrameType::ProfileWide if frame.command_id == 0x0b => frame.payload.get(1),
                _ => None,
            };
            (status == Some(&0)).then_some(())
        };
        self.try_until(address, &letter, Urgency::Order, question, answer)
            .await
    }

    pub async fn write(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        writes: Vec<(u16, AttributeValue)>,
    ) -> Result<(), MeshError> {
        let turn = self.with_known(address, |known| {
            let turn = known.turns.entry(endpoint).or_default();
            turn.clone()
        });
        // As for a command.
        let turn = turn.ok_or(MeshError::NoDevice)?;
        let _turn = turn.lock().await;
        self.ask_zcl(
            (address, endpoint, cluster),
            Urgency::Order,
            0x02,
            &WriteAttributes { writes }.encode(),
            // A single success stands for all of them (ZCL revision 8, 2.5.5).
            |frame| (frame.command_id == 0x04 && frame.payload == [0]).then_some(()),
        )
        .await
    }

    pub async fn command(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        command: u8,
        payload: &[u8],
    ) -> Result<(), MeshError> {
        let turn = self.with_known(address, |known| {
            let turn = known.turns.entry(endpoint).or_default();
            turn.clone()
        });
        // In the order in which they were asked for. One that has to be
        // repeated would otherwise undo what was asked for after it.
        let turn = turn.ok_or(MeshError::NoDevice)?;
        let _turn = turn.lock().await;
        // The confirmation of the transport is enough, so the device need not
        // send another one ("Disable Default Response", ZCL 2.4.1.1.4).
        let message = |sequence, _: u16| {
            let mut frame = ZclFrame::cluster_specific(sequence, command, payload.to_vec());
            frame.control.disable_default_response = true;
            frame.encode()
        };
        let letter = Letter {
            endpoint,
            profile: self.profile(address, endpoint),
            cluster,
            message: &message,
        };
        let no_question = |_, _| None;
        self.try_until(address, &letter, Urgency::Order, no_question, |_| Some(()))
            .await
    }

    /// Try to send `letter` once. Returns whether it has arrived.
    pub async fn tell_once(&self, short: u16, letter: &Letter<'_>) -> bool {
        let Some(ncp) = self.ncp.borrow().clone() else {
            return false;
        };
        if short == NOWHERE {
            return false;
        }
        let message = (letter.message)(self.next_sequence(), short);
        self.deliver(&ncp, short, letter, &message, Urgency::Order)
            .await
    }

    /// Send something to a device that has just asked for it. Nothing depends
    /// on whether it arrives: the device asks again.
    pub async fn reply(&self, short: u16, aps: ApsFrame, frame: &ZclFrame) {
        let Some(ncp) = self.ncp.borrow().clone() else {
            return;
        };
        let letter = Letter {
            endpoint: aps.source_endpoint,
            profile: aps.profile,
            cluster: aps.cluster,
            message: &|_, _| Vec::new(),
        };
        self.deliver(&ncp, short, &letter, &frame.encode(), Urgency::Question)
            .await;
    }

    /// Ask who has the address `short`.
    pub async fn who_is(&self, short: u16) -> Option<Eui64> {
        let ncp = self.ncp.borrow().clone()?;
        if let Ok(Some(address)) = ncp.eui64_of(short).await {
            return Some(Eui64(address));
        }
        let zdo = |sequence| Some(Question::Zdo { short, sequence });
        let (sequence, asked) = self.free_sequence(zdo).await;
        let mut asked = asked?;
        let letter = Letter {
            endpoint: 0,
            profile: 0,
            cluster: zdo::cluster::IEEE_ADDR,
            message: &|_, _| Vec::new(),
        };
        let message = zdo::ieee_addr(sequence, short);
        let arrived = self
            .deliver(&ncp, short, &letter, &message, Urgency::Question)
            .await;
        let answer = if arrived {
            let time = self.config.timing.answer;
            timeout(time, &mut asked.answer).await.ok()
        } else {
            None
        };
        zdo::address_in(&answer?.ok()?)
    }

    /// The profile of an endpoint. Lamps of the time before Zigbee 3.0 say
    /// Light Link, and answer to Home Automation, as they have to.
    fn profile(&self, address: Eui64, endpoint: u8) -> u16 {
        const LIGHT_LINK: u16 = 0xc05e;
        let told = self.with_known(address, |known| {
            known
                .device
                .endpoint(endpoint)
                .map(|endpoint| endpoint.profile)
        });
        match told.flatten() {
            None | Some(LIGHT_LINK) => HOME_AUTOMATION,
            Some(profile) => profile,
        }
    }
}
