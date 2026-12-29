// SPDX-License-Identifier: Apache-2.0
//! Which devices there are, and where they are reached.

use super::control::{Order, not_connected};
use super::entities::{identifier, is_ours, one_line};
use super::place::{ONLINE, Place};
use cave_home_hub::{Command, ControlError, Home, Refused};
use cave_home_mqtt::runtime::Message;
use cave_home_tasmota::{DeviceTopic, FullTopic, MacAddress, Outgoing, Output, TopicError};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// How many devices the adapter takes in at a time, and how many the home
/// remembers, with those that are away.
///
/// Each of these devices needs an address in the network of the home, and a
/// network as routers set it up has this many. There is a limit because
/// nothing else sets one: any topic can be that of a device, and a device the
/// home has got to know stays in its file until somebody removes it.
pub const MAX_DEVICES: usize = 254;

/// How long after its `Online` a device is asked for the first time.
///
/// It says that it is there before it listens (ADR-036, decision 5). A
/// question that comes at once is lost, and is asked again after a second.
/// And when another device has the same topic, only that one would hear it.
/// That there are two would be noticed after the last question, and until
/// then the home would take them for one.
///
/// It is the same when a device says that it goes. It may listen for a moment
/// longer, and is not the one that is to answer.
const FIRST_MOMENT: Duration = Duration::from_millis(500);

/// How long after a gap in the messages all devices are asked again. There may
/// be more gaps right behind the first one.
const SETTLING: Duration = Duration::from_secs(1);

/// What the last will of a device says when it is not there.
const OFFLINE: &[u8] = b"Offline";

/// See [`Tasmota::start_with`](super::Tasmota::start_with).
type CanHave = dyn Fn(&str, &str, bool) -> bool + Send;

/// The devices that are there, and those that have been and may come back.
pub struct Devices {
    pub can_have: Box<CanHave>,
    full_topic: FullTopic,
    last_wills: LastWills,
    home: Home,
    /// Where the home sends its orders.
    orders: mpsc::Sender<Order>,
    /// By topic. A device is at one place only.
    places: BTreeMap<DeviceTopic, Place>,
    /// When everybody is asked again, because messages are missing.
    makes_up_at: Option<Instant>,
    /// Whether the log says that there is no room for another device.
    is_said_full: bool,
    /// The topics that no device can have, as far as the log names them. There
    /// are five of them ([`TopicError`]).
    said_unusable: BTreeSet<String>,
    /// The topics of which the log says that somebody else is there than it says.
    said_not_itself: BTreeSet<DeviceTopic>,
}

/// What a message is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum About {
    /// The last will: the device is there.
    Online,
    /// The last will: it is not.
    Offline,
    /// The last will has been taken away. A device does that when it has
    /// another topic from now on (`SetOption10`), and a person who clears what
    /// the broker has kept.
    Moved,
    /// Anything else.
    Other,
}

/// The topics of the last wills: `tele/`, the topic of a device, `/LWT`.
struct LastWills {
    before: String,
    behind: String,
}

impl LastWills {
    fn new(full_topic: &FullTopic) -> Self {
        let [_answers, by_itself] = full_topic.filters();
        // The first `+` is the device, the last one the name of the message.
        let (before, behind) = by_itself.split_once('+').unwrap_or_default();
        Self {
            before: before.to_owned(),
            behind: behind.replace('+', "LWT"),
        }
    }

    /// The last will of the device at `topic`, or those of all with `+`.
    fn of(&self, topic: &str) -> String {
        format!("{}{topic}{}", self.before, self.behind)
    }

    /// The topic of the device whose last will is published on `topic`.
    fn device<'t>(&self, topic: &'t str) -> Option<&'t str> {
        topic
            .strip_prefix(&*self.before)?
            .strip_suffix(&*self.behind)
    }

    fn about(&self, message: &Message) -> About {
        match &*message.payload {
            _ if self.device(&message.topic).is_none() => About::Other,
            ONLINE => About::Online,
            OFFLINE => About::Offline,
            b"" => About::Moved,
            _ => About::Other,
        }
    }
}

impl Devices {
    pub fn new(full_topic: FullTopic, home: Home, orders: mpsc::Sender<Order>) -> Self {
        Self {
            can_have: Box::new(|_: &str, _: &str, _: bool| true),
            last_wills: LastWills::new(&full_topic),
            full_topic,
            home,
            orders,
            places: BTreeMap::new(),
            makes_up_at: None,
            is_said_full: false,
            said_unusable: BTreeSet::new(),
            said_not_itself: BTreeSet::new(),
        }
    }

    /// Take in a message, and tell the home what it changes. Returns what to
    /// ask its device now.
    ///
    /// # Errors
    /// [`Refused::Stopped`]: there is no home any more to tell anything.
    pub fn hear(&mut self, message: &Message, now: Instant) -> Result<Option<Outgoing>, Refused> {
        if message.missed > 0 {
            self.makes_up_at.get_or_insert(now + SETTLING);
        }
        let about = self.last_wills.about(message);
        let (topic, is_kept) = (&message.topic, message.retained);
        let incoming = match self.full_topic.incoming(topic, &message.payload, is_kept) {
            Ok(incoming) => incoming,
            Err(error) => {
                if about == About::Online {
                    self.note_unusable(error, topic);
                }
                return Ok(None);
            }
        };
        let topic = incoming.device().clone();
        if about == About::Other && is_kept {
            // What was kept for later can be older than the last change, or
            // from another device, and it comes in any order. The device is
            // asked instead.
            return Ok(None);
        }

        if !self.places.contains_key(&topic) {
            // One that is not there cannot say who it is. It will come back.
            let is_new = incoming.introduces_a_device() && about != About::Offline;
            if !is_new || !self.has_room(&topic) {
                return Ok(None);
            }
            let last_will = self.last_wills.of(topic.as_str());
            let place = Place::new(&self.full_topic, &topic, last_will);
            self.places.insert(topic.clone(), place);
        }
        let Some(place) = self.places.get_mut(&topic) else {
            return Ok(None);
        };
        match about {
            // It was fetched once more, and is no news.
            About::Online if is_kept && place.is_there() => return Ok(None),
            About::Offline if is_kept && !place.is_there() => return Ok(None),
            // It has just begun, unless it was there before the hub was.
            About::Online => place.starts(if is_kept { now } else { now + FIRST_MOMENT }),
            About::Offline | About::Moved => {
                place.leaves(&self.home, about == About::Moved, now + FIRST_MOMENT)?;
                return Ok(None);
            }
            About::Other => {}
        }
        let said = place.says_it_is();
        let changes = place.hears(&incoming, now);

        let address = place.says_it_is();
        let is_new = address != place.address;
        // Asked each time it has connected: it can have got a sign-in of its own.
        if let Some(address) = address.filter(|_| is_new || address != said) {
            let mut others = self.places.iter().filter(|(other, _)| **other != topic);
            let is_elsewhere =
                others.any(|(_, one)| one.address == Some(address) && one.is_there());
            if !(self.can_have)(topic.as_str(), &address.to_string(), is_elsewhere) {
                self.note_not_itself(&topic);
                self.forget(&topic)?;
                return Ok(None);
            }
        }
        if let Some(address) = address.filter(|_| is_new) {
            if !self.is_remembered(address) {
                self.note_full(&topic);
                self.forget(&topic)?;
                return Ok(None);
            }
            self.moves_in(&topic, address, now)?;
        }
        let Some(place) = self.places.get_mut(&topic) else {
            return Ok(None);
        };
        place.show(&self.home, &self.orders, &changes)?;
        Ok(place.ask(now))
    }

    /// The device at `topic` has said that it is `address`, and is another one
    /// than the one that was there before, if there was one.
    fn moves_in(
        &mut self,
        topic: &DeviceTopic,
        address: MacAddress,
        now: Instant,
    ) -> Result<(), Refused> {
        for place in self.places.values_mut() {
            if place.address == Some(address) {
                // Where it was before there can be somebody else.
                place.is_left(now + FIRST_MOMENT)?;
            } else if place.is_shared_with(address) {
                // What the home knows of the one that has stayed there can be
                // from this one, its name for example.
                place.starts_over(now);
            }
        }
        let place = self.places.get_mut(topic);
        place.map_or(Ok(()), |place| place.is_taken_by(Some(address)))
    }

    /// Nobody is reached at `topic` any more. The home still knows the device
    /// that was, and the device can come back, here or somewhere else.
    fn forget(&mut self, topic: &DeviceTopic) -> Result<(), Refused> {
        let place = self.places.remove(topic);
        place.map_or(Ok(()), |mut place| place.hide())
    }

    /// Whether another device can be taken in. If not, the log says so.
    fn has_room(&mut self, topic: &DeviceTopic) -> bool {
        if self.places.len() < MAX_DEVICES {
            return true;
        }
        // A device that is there comes before somebody who may be.
        let mut places = self.places.iter();
        let vacant = places.find(|(_, place)| place.is_vacant());
        let Some(vacant) = vacant.map(|(vacant, _)| vacant.clone()) else {
            self.note_full(topic);
            return false;
        };
        self.places.remove(&vacant);
        true
    }

    /// Whether the home knows the device with this address, or can still get
    /// to know it.
    fn is_remembered(&self, address: MacAddress) -> bool {
        let known = self.home.devices().list();
        let mut ours = known.iter().filter(|device| is_ours(device));
        let own = identifier(address);
        known.iter().any(|device| device.identifiers.contains(&own))
            || ours.nth(MAX_DEVICES - 1).is_none()
    }

    /// There is no room for the device at `topic`. The log says so once.
    fn note_full(&mut self, topic: &DeviceTopic) {
        if !self.is_said_full {
            self.is_said_full = true;
            tracing::warn!(
                target: "cave_home_devices",
                "your home has room for {MAX_DEVICES} Tasmota devices, and all of it is taken; \
                 the one with the topic `{}` and any further one are left out",
                one_line(topic.as_str()).unwrap_or_default()
            );
        }
    }

    /// The device at `topic` has the MAC address of another one. The log says so once.
    fn note_not_itself(&mut self, topic: &DeviceTopic) {
        let is_known = self.said_not_itself.contains(topic);
        if is_known || self.said_not_itself.len() >= MAX_DEVICES {
            return;
        }
        self.said_not_itself.insert(topic.clone());
        tracing::warn!(
            target: "cave_home_devices",
            "the device with the topic `{topic}` has the MAC address of another one, or another \
             one than before, and one of the two has a sign-in of its own: your home does not \
             show it — if it has taken the place of the other one, take that sign-in away and \
             make a new one with `cave-home device-sign-in`",
            topic = one_line(topic.as_str()).unwrap_or_default()
        );
    }

    /// A device has announced itself on `topic`, and cannot be taken in.
    fn note_unusable(&mut self, error: TopicError, topic: &str) {
        let is_word = matches!(error, TopicError::ForEveryDevice | TopicError::LikeAPrefix);
        let Some(topic) = self.last_wills.device(topic).filter(|_| is_word) else {
            return;
        };
        if self.said_unusable.insert(topic.to_owned()) {
            tracing::warn!(
                target: "cave_home_devices",
                "a device has the topic `{topic}`, which no device can have for itself, so your \
                 home cannot show it; give the device a topic of its own"
            );
        }
    }

    /// When there is something to do if nobody says anything until then:
    /// [`Self::makes_up`], or a question that is [due](Self::due).
    pub fn next_moment(&self) -> Option<Instant> {
        let places = self.places.values();
        places
            .filter_map(Place::next_moment)
            .chain(self.makes_up_at)
            .min()
    }

    /// Whether it is time to make up for messages that are missing. Everybody
    /// is asked again then, and the [last wills](Self::last_wills) have to be
    /// fetched once more: a device can have come or gone.
    pub fn makes_up(&mut self, now: Instant) -> bool {
        if self.makes_up_at.is_none_or(|at| now < at) {
            return false;
        }
        self.makes_up_at = None;
        for place in self.places.values_mut() {
            if place.is_there() {
                place.starts_over(now);
            }
        }
        true
    }

    /// The filter for the last wills of all devices.
    pub fn last_wills(&self) -> String {
        self.last_wills.of("+")
    }

    /// The questions that are due. A topic where nobody has answered them is
    /// that of nobody then.
    pub fn due(&mut self, now: Instant) -> Vec<Outgoing> {
        let places = self.places.values_mut();
        let questions = places.filter_map(|place| place.ask(now)).collect();
        self.places.retain(|_, place| !place.is_over());
        questions
    }

    /// What to tell the device with this address, and where it is reached now.
    ///
    /// # Errors
    /// The device is not there, or has no such output.
    pub fn messages(
        &self,
        address: MacAddress,
        output: Output,
        command: &Command,
    ) -> Result<Vec<Outgoing>, ControlError> {
        let mut places = self.places.values();
        places
            .find(|place| place.address == Some(address))
            .filter(|place| place.is_there())
            .ok_or_else(not_connected)?
            .messages(output, command)
    }

    /// The device with this address was told something for `output`.
    pub fn has_told(&mut self, address: MacAddress, output: Output) {
        let mut places = self.places.values_mut();
        if let Some(place) = places.find(|place| place.address == Some(address)) {
            place.has_told(output);
        }
    }

    /// Nobody speaks for the devices any more.
    pub fn leave(&mut self) {
        for place in self.places.values_mut() {
            if place.hide().is_err() {
                // The home has stopped before.
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! What cannot be seen from outside: an order that was given when the
    //! device was there and arrives when it has gone, and the order in which
    //! the broker hands out what it has kept.

    use super::{Devices, MacAddress, Order};
    use cave_home_hub::{Command, ControlError, Home, HomeConfig};
    use cave_home_mqtt::packet::QoS;
    use cave_home_mqtt::runtime::Message;
    use cave_home_tasmota::{FullTopic, Outgoing, Output};
    use std::path::PathBuf;
    use std::time::Instant;
    use tokio::sync::mpsc;

    type TestError = Box<dyn std::error::Error>;
    type TestResult = Result<(), TestError>;

    const ADDRESS: &str = r#"{"StatusNET":{"Mac":"00:00:5E:00:53:01"}}"#;

    /// The adapter without its task, and a home that has no devices yet.
    struct Adapter {
        devices: Devices,
        home: Home,
        folder: PathBuf,
        _waiting: mpsc::Receiver<Order>,
    }

    impl Adapter {
        /// The home has a folder of its own, named after the test.
        fn new(name: &str) -> Result<Self, TestError> {
            let folder = format!("cave-home-devices-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(folder);
            // Left over from an earlier process with the same number, if at all.
            let _ = std::fs::remove_dir_all(&folder);
            let home = Home::start(HomeConfig {
                data_dir: folder.clone(),
            })?;
            let (orders, waiting) = mpsc::channel(1);
            Ok(Self {
                devices: Devices::new(FullTopic::default(), home.clone(), orders),
                home,
                folder,
                _waiting: waiting,
            })
        }
    }

    impl Drop for Adapter {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn says(topic: &str, payload: &'static str) -> Message {
        Message {
            topic: topic.to_owned(),
            payload: payload.into(),
            qos: QoS::AtMostOnce,
            retained: false,
            missed: 0,
        }
    }

    #[test]
    fn an_order_for_a_device_that_has_just_gone_is_refused() -> TestResult {
        let mut adapter = Adapter::new("order")?;
        let devices = &mut adapter.devices;
        let address: MacAddress = "00:00:5E:00:53:01".parse()?;
        let messages = |devices: &Devices| devices.messages(address, Output::FIRST, &Command::ON);
        let not_there = "it is not connected to your home".to_owned();
        let not_there = Err(ControlError::Unreachable(not_there));
        assert_eq!(messages(devices), not_there, "nobody has heard of it");

        for message in [
            says("tele/lamp/LWT", "Online"),
            says("stat/lamp/STATUS5", ADDRESS),
        ] {
            devices.hear(&message, Instant::now())?;
        }
        // It has not said yet that it has an output.
        assert_eq!(messages(devices), Err(ControlError::NotSupported));
        devices.hear(&says("stat/lamp/POWER", "OFF"), Instant::now())?;
        let expected = Outgoing {
            topic: "cmnd/lamp/POWER1".to_owned(),
            payload: "1".to_owned(),
        };
        assert_eq!(messages(devices), Ok(vec![expected]));
        devices.hear(&says("tele/lamp/LWT", "Offline"), Instant::now())?;
        assert_eq!(messages(devices), not_there);
        Ok(())
    }

    /// It can be from the device that had this topic before, and must not be
    /// taken for this one's when it happens to come behind the last will.
    #[test]
    fn what_was_kept_says_no_more_than_that_a_device_is_there() -> TestResult {
        let online = says("tele/lamp/LWT", "Online");
        let start = r#"{"Info1":{"Module":"Desk lamp","Version":"9.1.0"}}"#;
        let start = says("tele/lamp/INFO1", start);
        for (name, kept) in [("before", [&online, &start]), ("behind", [&start, &online])] {
            let mut adapter = Adapter::new(name)?;
            for message in kept {
                let kept = Message {
                    retained: true,
                    ..message.clone()
                };
                adapter.devices.hear(&kept, Instant::now())?;
            }
            for (topic, payload) in [
                ("stat/lamp/STATUS5", ADDRESS),
                ("stat/lamp/RESULT", r#"{"DeviceName":"Reading lamp"}"#),
                ("stat/lamp/STATUS", r#"{"Status":{"Module":1}}"#),
                ("stat/lamp/STATUS11", r#"{"StatusSTS":{"POWER":"OFF"}}"#),
            ] {
                let message = says(topic, payload);
                adapter.devices.hear(&message, Instant::now())?;
            }
            let is_off = adapter.home.states().is_state("switch.reading_lamp", "off");
            assert!(is_off, "`Online` {name} the rest");
            let known = adapter.home.devices().list();
            let known: Vec<_> = known
                .iter()
                .map(|device| (&device.model, &device.sw_version))
                .collect();
            assert_eq!(known, [(&None, &None)], "`Online` {name} the rest");
        }
        Ok(())
    }
}
