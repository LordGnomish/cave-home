// SPDX-License-Identifier: Apache-2.0
//! Locks that are connected to the home themselves, over MQTT.
//!
//! What a lock says is on topics that the broker keeps, one for each number.
//! What the broker has kept can be old. It counts only together with a
//! `connected` that the broker has kept as well: the lock leaves a last will
//! there, so that this one is taken back when the lock goes. From a lock that
//! has just come, only what it has said since it had gone counts.
//!
//! A command goes out at `QoS` 0, and counts for what is left of [`Pace::fresh`]. The
//! broker keeps none of these for a lock that is not connected, and none for later
//! that waits behind something else. One that is on its way when the connection
//! stalls can still arrive until the broker gives the connection up
//! ([`DEFAULT_DELIVERY_TIMEOUT`](cave_home_mqtt::runtime::DEFAULT_DELIVERY_TIMEOUT)).
//! Whether the lock has it, the lock says itself, in its answer.

use super::bell::{Bell, Ring};
use super::board::{Board, Remembered, Source};
use super::codes::{self, Action, Fault, Kind, NukiId};
use super::orders::{Order, WAITING};
use super::story::Deed;
use super::things::Report;
use super::words::{NotDone, one_line};
use super::{LOG, MAX_DEVICES, Pace};
use cave_home_hub::Refused;
use cave_home_mqtt::packet::QoS;
use cave_home_mqtt::runtime::{Accepted, LocalClient, LocalClientError, Message, Publisher};
use parking_lot::Mutex;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until};

/// Before the id of a device in a topic.
const PREFIX: &str = "nuki/";

/// Where a device listens to what it is to do.
const COMMAND: &str = "lockAction";

/// How long a lock that has begun to talk may take until it has said who it is.
/// Its numbers arrive one by one.
const SETTLING: Duration = Duration::from_millis(500);

/// How long after a gap in the messages everything is fetched again. There may
/// be more gaps right behind the first one.
const AFTER_A_GAP: Duration = Duration::from_secs(1);

/// The topics of a device that say something the home wants to know.
///
/// There is one subscription for each of them, and none for all together: the
/// broker says whether anybody listens to a command, and that must not be the
/// home itself.
/// `connected` is the first one. So it is known of everything else that the broker
/// has kept whether it counts.
const NAMES: [&str; 15] = [
    "connected",
    "deviceType",
    "name",
    "firmware",
    "mode",
    "state",
    "batteryCritical",
    "batteryChargeState",
    "batteryCharging",
    "keypadBatteryCritical",
    "doorsensorState",
    "doorsensorBatteryCritical",
    "ringactionTimestamp",
    // These two are no states, and nobody keeps them.
    "lockActionEvent",
    "commandResponse",
];

/// The longest value that is looked at. The name of a lock has 32 bytes.
const LONGEST_VALUE: usize = 256;

/// The locks that are connected to the broker.
pub struct Devices {
    board: Arc<Mutex<Board>>,
    pace: Pace,
    publisher: Publisher,
    orders: mpsc::Sender<Order>,
    places: BTreeMap<NukiId, Device>,
    /// When everything is fetched again, because messages are missing.
    makes_up_at: Option<Instant>,
}

/// What a device has said on one topic.
struct Said {
    text: String,
    /// Whether it may be from before the device was connected last.
    is_old: bool,
}

/// A command that a lock has and has not answered.
struct UnderWay {
    order: Order,
    action: Action,
    until: Instant,
}

struct Device {
    id: NukiId,
    /// The id as this device writes it in its topics.
    written: String,
    is_there: bool,
    /// Whether it has been there for as long as the broker has kept its words.
    was_there: bool,
    said: BTreeMap<&'static str, Said>,
    /// What the home knew of it before it said anything. A lock that connects
    /// again does not say everything once more.
    remembered: Option<Remembered>,
    /// When it is shown for the first time.
    shown_from: Option<Instant>,
    bell: Bell,
    under_way: Option<UnderWay>,
    /// What it was told last, and when.
    told: Option<(Action, Instant)>,
    waiting: VecDeque<Order>,
    /// Whether it still owes an answer, which can come at any time and be for
    /// any command then.
    owes: bool,
}

impl Device {
    fn new(id: NukiId, written: String, shown_from: Instant) -> Self {
        Self {
            id,
            written,
            is_there: false,
            was_there: false,
            said: BTreeMap::new(),
            remembered: None,
            shown_from: Some(shown_from),
            bell: Bell::default(),
            under_way: None,
            told: None,
            waiting: VecDeque::new(),
            owes: false,
        }
    }

    /// What it has said on the topic `name`, whenever that was.
    fn ever<T>(&self, name: &str, read: impl Fn(&str) -> Option<T>) -> Option<T> {
        read(&self.said.get(name)?.text)
    }

    /// What it has said on the topic `name`, if that still holds.
    fn now<T>(&self, name: &str, read: impl Fn(&str) -> Option<T>) -> Option<T> {
        let said = self.said.get(name).filter(|said| !said.is_old)?;
        read(&said.text)
    }

    fn kind(&self) -> Option<(Kind, &'static str)> {
        if self.said.contains_key("deviceType") {
            return self.ever("deviceType", number).and_then(codes::kind);
        }
        let before = self.remembered.as_ref()?;
        Some((before.kind, before.model))
    }

    fn mode(&self) -> Option<u8> {
        self.now("mode", number)
    }

    /// Everything that holds now. `None` while nobody knows what it is.
    fn report(&self) -> Option<Report> {
        let (kind, model) = self.kind()?;
        let before = self.remembered.as_ref();
        let name = self.ever("name", one_line).or_else(|| before?.name.clone());
        let firmware = self
            .ever("firmware", one_line)
            .or_else(|| before?.firmware.clone());
        Some(Report {
            id: self.id,
            kind,
            model,
            name: name.unwrap_or_else(|| format!("Nuki {}", self.id)),
            firmware,
            is_there: self.is_there,
            state: self.now("state", number),
            mode: self.mode(),
            door: self.now("doorsensorState", number),
            battery_percent: self
                .now("batteryChargeState", number)
                .filter(|percent| *percent <= 100),
            battery_critical: self.now("batteryCritical", yes_or_no),
            battery_charging: self.now("batteryCharging", yes_or_no),
            door_sensor_battery_critical: self.now("doorsensorBatteryCritical", yes_or_no),
            keypad_battery_critical: self.now("keypadBatteryCritical", yes_or_no),
        })
    }

    /// It has said `text` on the topic `name`. `is_kept`: the broker says so,
    /// which has kept it for whoever asks.
    fn says(&mut self, name: &'static str, text: &str, is_kept: bool) {
        // What it has said since it is there is no older for being fetched
        // once more.
        let is_known = self.said.get(name).is_some_and(|before| !before.is_old);
        let is_old = is_kept && !self.was_there && !is_known;
        let text = text.to_owned();
        self.said.insert(name, Said { text, is_old });
    }

    /// It has come or gone.
    fn is_connected(&mut self, is_there: bool, is_kept: bool) {
        if is_there {
            self.was_there |= is_kept && !self.is_there;
            self.is_there = true;
            return;
        }
        self.was_there = false;
        self.is_there = false;
        self.bell.is_lost();
        self.told = None;
        self.owes = false;
        for said in self.said.values_mut() {
            said.is_old = true;
        }
        if let Some(UnderWay { order, .. }) = self.under_way.take() {
            order.answer(Err(NotDone::LostMeanwhile));
        }
        for order in self.waiting.drain(..) {
            order.answer(Err(NotDone::NotConnected));
        }
    }

    /// Whether it says that somebody rings, at the time `now`.
    fn is_rung(&mut self, now: OffsetDateTime) -> bool {
        let read = |text: &str| OffsetDateTime::parse(text, &Rfc3339).ok();
        let ring = self.now("ringactionTimestamp", read);
        // No topic says whether it is over.
        let ring = ring.map(|at| Ring { at, is_now: None });
        ring.is_some_and(|ring| self.bell.is_told(ring, now))
    }

    /// Answer those whose time is over at `now`.
    fn gives_up(&mut self, now: Instant, pace: &Pace) {
        if let Some(late) = self.under_way.take_if(|under_way| under_way.until <= now) {
            self.owes = true;
            late.order.answer(Err(NotDone::NoAnswer));
        }
        let is_old = |order: &Order| !order.is_fresh(now, pace.fresh);
        while self.waiting.front().is_some_and(is_old) {
            if let Some(old) = self.waiting.pop_front() {
                old.answer(Err(NotDone::TooLate));
            }
        }
    }

    /// When the time of somebody is over.
    fn next_moment(&self, pace: &Pace) -> Option<Instant> {
        let under_way = self.under_way.as_ref().map(|under_way| under_way.until);
        let waiting = self.waiting.front().map(|order| order.until(pace.fresh));
        [self.shown_from, under_way, waiting]
            .into_iter()
            .flatten()
            .min()
    }
}

fn number(text: &str) -> Option<u8> {
    text.parse().ok()
}

fn yes_or_no(text: &str) -> Option<bool> {
    text.parse().ok()
}

/// The device and the name in a topic.
fn read_topic(topic: &str) -> Option<(NukiId, &str, &'static str)> {
    let (written, name) = topic.strip_prefix(PREFIX)?.split_once('/')?;
    let name = NAMES.into_iter().find(|known| *known == name)?;
    Some((NukiId::from_hex(written)?, written, name))
}

impl Devices {
    fn new(board: Arc<Mutex<Board>>, pace: Pace, client: &LocalClient) -> (Self, Orders) {
        let (orders, waiting) = mpsc::channel(WAITING);
        let devices = Self {
            board,
            pace,
            publisher: client.publisher(),
            orders,
            places: BTreeMap::new(),
            makes_up_at: None,
        };
        (devices, waiting)
    }

    /// Take in a message, and tell the home what it changes.
    async fn hear(&mut self, message: &Message, now: Instant) -> Result<(), Refused> {
        if message.missed > 0 {
            self.makes_up_at.get_or_insert(now + AFTER_A_GAP);
        }
        let Some((id, written, name)) = read_topic(&message.topic) else {
            return Ok(());
        };
        if !self.places.contains_key(&id) {
            if self.places.len() >= MAX_DEVICES {
                self.board.lock().has_room(id, written);
                return Ok(());
            }
            let mut device = Device::new(id, written.to_owned(), now + SETTLING);
            device.remembered = self.board.lock().remembers(id);
            self.places.insert(id, device);
        }
        let Some(device) = self.places.get_mut(&id) else {
            return Ok(());
        };
        let text = Some(&*message.payload)
            .filter(|payload| payload.len() <= LONGEST_VALUE)
            .and_then(|payload| std::str::from_utf8(payload).ok())
            .unwrap_or_default();
        match name {
            "lockActionEvent" | "commandResponse" if message.retained => return Ok(()),
            "lockActionEvent" => return self.is_told_of(id, text, now),
            "commandResponse" => {
                device.answers(text);
                self.go_on(id, now).await;
                return self.show(id);
            }
            "connected" => {
                written.clone_into(&mut device.written);
                device.is_connected(text == "true", message.retained);
            }
            _ => device.says(name, text, message.retained),
        }
        if name == "ringactionTimestamp" {
            let mut board = self.board.lock();
            if device.is_rung(board.now()) {
                board.rings(Source::Itself, id)?;
            }
        }
        self.show(id)
    }

    /// Have the home show the device `id`, unless it has only begun to talk.
    fn show(&self, id: NukiId) -> Result<(), Refused> {
        let device = self.places.get(&id);
        let device = device.filter(|device| device.shown_from.is_none());
        let Some(report) = device.and_then(Device::report) else {
            return Ok(());
        };
        let mut board = self.board.lock();
        board.show(Source::Itself, report, &self.orders)
    }

    /// The device `id` is about to do something.
    fn is_told_of(&self, id: NukiId, text: &str, now: Instant) -> Result<(), Refused> {
        let device = self.places.get(&id);
        let deed = device.and_then(|device| {
            let (kind, _) = device.kind()?;
            let deed = Deed::from_event(kind, text)?;
            let is_ours = device.told.is_some_and(|(action, since)| {
                action == deed.action && now <= since + self.pace.action
            });
            Some(deed.or_ours(is_ours))
        });
        deed.map_or(Ok(()), |deed| {
            self.board.lock().hears_of(Source::Itself, id, deed)
        })
    }

    /// Take an order of the home.
    async fn take(&mut self, order: Order, now: Instant) {
        let id = order.id;
        match self.places.get_mut(&id) {
            Some(device) => device.waiting.push_back(order),
            None => order.answer(Err(NotDone::NotConnected)),
        }
        self.go_on(id, now).await;
    }

    /// Give the device `id` its next order, if it has answered the one before.
    /// A lock can do one thing at a time, and does not say which command it
    /// answers.
    async fn go_on(&mut self, id: NukiId, now: Instant) {
        let Some(device) = self.places.get_mut(&id) else {
            return;
        };
        device.gives_up(now, &self.pace);
        while device.under_way.is_none() {
            let Some(order) = device.waiting.pop_front() else {
                return;
            };
            if !device.is_there {
                order.answer(Err(NotDone::NotConnected));
                continue;
            }
            let kind = device.kind().map(|(kind, _)| kind);
            let action = kind.and_then(|kind| order.wish.action(kind, device.mode()));
            let Some(action) = action else {
                order.answer(Err(NotDone::CannotDoThat));
                continue;
            };
            let topic = format!("{PREFIX}{}/{COMMAND}", device.written);
            let payload = action.code().to_string();
            let left = order.until(self.pace.fresh).saturating_duration_since(now);
            let publisher = self.publisher.expiring_after(left);
            match publisher.publish(&topic, payload, QoS::AtMostOnce).await {
                Ok(Accepted::ForSubscribers) => {
                    device.told = Some((action, now));
                    let until = now + self.pace.action;
                    device.under_way = Some(UnderWay {
                        order,
                        action,
                        until,
                    });
                }
                Ok(Accepted::NoSubscribers) => {
                    order.answer(Err(NotDone::NotAllowedInTheApp));
                }
                Err(LocalClientError::Closed) => order.answer(Err(NotDone::Ended)),
                Err(_) => order.answer(Err(NotDone::NotConnected)),
            }
        }
    }

    /// When there is something to do if nobody says anything until then.
    fn next_moment(&self) -> Option<Instant> {
        let devices = self.places.values();
        devices
            .filter_map(|device| device.next_moment(&self.pace))
            .chain(self.makes_up_at)
            .min()
    }

    /// Do what is due at `now`.
    async fn is_due(&mut self, now: Instant, client: &LocalClient) -> Result<(), Refused> {
        if self.makes_up_at.is_some_and(|at| at <= now) {
            self.makes_up_at = None;
            // It fails if the broker has ended. The next message says so too.
            let _ = subscribe(client).await;
        }
        let ids: Vec<NukiId> = self.places.keys().copied().collect();
        for id in ids {
            self.go_on(id, now).await;
            let Some(device) = self.places.get_mut(&id) else {
                continue;
            };
            if device.shown_from.take_if(|from| *from <= now).is_some() {
                if device.kind().is_none() {
                    tracing::warn!(
                        target: LOG,
                        "the lock with the number {id} does not say what it is, or is of a kind \
                         that your home does not know, so your home cannot show it"
                    );
                }
                self.show(id)?;
            }
        }
        Ok(())
    }
}

impl Device {
    /// It has answered a command with the number `text`. An answer that nobody
    /// waits for comes twice, or too late, or somebody else has asked.
    fn answers(&mut self, text: &str) {
        let Some(code) = number(text) else {
            return;
        };
        if let Some(UnderWay { order, action, .. }) = self.under_way.take() {
            let kind = self.kind().map_or(Kind::Lock, |(kind, _)| kind);
            let fault = Fault::from_code(kind, code).map(NotDone::Fault);
            // A lock that was so already tells of no state. That it is done is
            // its own word for how it is, unless it can be for another command.
            let is_done = fault.is_none() && !self.owes;
            let state = match action {
                Action::Lock => Some("1"),
                Action::Unlock => Some("3"),
                _ => None,
            };
            let is_unknown = self.now("state", number).is_none();
            if let Some(state) = state.filter(|_| is_done && is_unknown) {
                self.says("state", state, false);
            }
            order.answer(fault.map_or(Ok(()), Err));
        }
    }
}

type Orders = mpsc::Receiver<Order>;

/// Hear from now on what the devices say, and what they have said before.
pub async fn subscribe(client: &LocalClient) -> Result<(), LocalClientError> {
    for name in NAMES {
        client.subscribe(&format!("{PREFIX}+/{name}")).await?;
    }
    Ok(())
}

/// Look after the locks on the broker of `client`, which is
/// [subscribed](subscribe), until `stopped` says so, or the broker or the home
/// has ended.
pub async fn run(
    mut client: LocalClient,
    board: Arc<Mutex<Board>>,
    pace: Pace,
    mut stopped: watch::Receiver<()>,
) {
    let (mut devices, mut orders) = Devices::new(board.clone(), pace, &client);
    loop {
        // In this order: what somebody wants does not wait behind everything
        // the locks have to say.
        let done = tokio::select! {
            biased;
            _ = stopped.changed() => break,
            Some(order) = orders.recv() => {
                devices.take(order, Instant::now()).await;
                Ok(())
            }
            () = until(devices.next_moment()) => devices.is_due(Instant::now(), &client).await,
            message = client.next() => {
                let Some(message) = message else {
                    break;
                };
                devices.hear(&message, Instant::now()).await
            }
        };
        if done.is_err() {
            // The home has stopped.
            break;
        }
    }
    // Whoever is about to send an order gets an answer as well.
    orders.close();
    while let Some(order) = orders.recv().await {
        order.answer(Err(NotDone::Ended));
    }
    // An error is a home that has stopped before.
    let _ = board.lock().hide(Source::Itself, None);
}

/// Wait until `moment`, for ever if there is none.
pub async fn until(moment: Option<Instant>) {
    match moment {
        Some(moment) => sleep_until(moment).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is known of the state after the words in `said`: the topic, the
    /// word, and whether the broker has kept it.
    fn state(said: &[(&'static str, &str, bool)]) -> Option<u8> {
        let mut device = Device::new(NukiId(1), "1".to_owned(), Instant::now());
        for (name, text, is_kept) in said {
            if *name == "connected" {
                device.is_connected(*text == "true", *is_kept);
            } else {
                device.says(name, text, *is_kept);
            }
        }
        device.now("state", number)
    }

    const KEPT: bool = true;
    const NOW: bool = false;

    #[test]
    fn what_was_kept_counts_only_for_a_lock_that_was_there_all_the_time() {
        let there_before = ("connected", "true", KEPT);
        let comes = ("connected", "true", NOW);
        let goes = ("connected", "false", NOW);
        for (said, expected) in [
            // The hub starts, and the lock is there.
            (&[there_before, ("state", "1", KEPT)][..], Some(1)),
            // It has gone before.
            (&[("connected", "false", KEPT), ("state", "1", KEPT)], None),
            // It comes while the hub starts. The state is from before.
            (&[comes, ("state", "1", KEPT)], None),
            (&[comes, ("state", "1", KEPT), ("state", "3", NOW)], Some(3)),
            // It says how it is before it says that it is there.
            (&[("state", "1", NOW), comes], Some(1)),
            // It goes and comes back.
            (&[comes, ("state", "1", NOW), goes], None),
            (&[comes, ("state", "1", NOW), goes, comes], None),
            (&[there_before, ("state", "1", KEPT), goes, comes], None),
            // Everything is fetched once more, because something was lost.
            (
                &[
                    there_before,
                    ("state", "1", KEPT),
                    there_before,
                    ("state", "1", KEPT),
                ],
                Some(1),
            ),
            (
                &[
                    comes,
                    ("state", "1", NOW),
                    there_before,
                    ("state", "1", KEPT),
                ],
                Some(1),
            ),
            (
                &[
                    comes,
                    ("state", "1", NOW),
                    there_before,
                    ("state", "3", KEPT),
                ],
                Some(3),
            ),
            // It has come back, and has not said how it is. The broker has only
            // what it had before.
            (
                &[
                    comes,
                    ("state", "1", NOW),
                    goes,
                    comes,
                    there_before,
                    ("state", "1", KEPT),
                ],
                None,
            ),
            (
                &[
                    comes,
                    ("state", "1", NOW),
                    goes,
                    comes,
                    ("state", "3", KEPT),
                ],
                None,
            ),
            // Nobody understands it.
            (&[comes, ("state", "1", NOW), ("state", "", NOW)], None),
        ] {
            assert_eq!(state(said), expected, "{said:?}");
        }
    }

    #[test]
    fn only_the_topics_of_locks_are_read() {
        let read = |topic| read_topic(topic).map(|(id, written, name)| (id.0, written, name));
        let expected = Some((0x2B00_F1C4, "2b00f1c4", "state"));
        assert_eq!(read("nuki/2b00f1c4/state"), expected);
        for topic in [
            "nuki/2B00F1C4/lockAction",
            "nuki/x/state",
            "nuki/state",
            "a/1/state",
        ] {
            assert_eq!(read(topic), None, "{topic}");
        }
    }
}
