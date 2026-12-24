// SPDX-License-Identifier: Apache-2.0
//! One device, and what the home is told about it.
//!
//! A [`Device`] of cave-home-tasmota keeps everything a device has ever said.
//! The home must not take something old for something new, so there is a new
//! `Device` for each connection, and what it knows has been said since then
//! ([`Place::device`]). The one before stands in until the device has
//! introduced itself again ([`Place::before`]). It says what the device is,
//! not how it is: which outputs it has, so that a lamp can be switched as soon
//! as it is back.
//!
//! What is known of a device belongs to it, and its last will to its topic. When
//! that says that nobody is there it may be about somebody else, so whoever is
//! there is asked before the home believes it ([`Presence::InDoubt`]).

use super::MAX_DEVICES;
use super::control::{Order, Outlet};
use super::entities::{
    LIGHT, PLATFORM, attributes, belongs_to, entities, mireds, on_the_wheel, one_line, percent,
};
use cave_home_hub::command::{Color, TurnOn};
use cave_home_hub::{Attributes, Command, ControlError, Home, NewEntity, OwnEntity, Refused};
use cave_home_tasmota::{
    Change, Command as Tell, Device, DeviceTopic, FullTopic, Incoming, LightKind, MacAddress,
    Outgoing, Output,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;

/// The state of an entity whose device has said something nobody understands.
const UNKNOWN: &str = "unknown";

/// What the last will of a device says for as long as it is there.
pub const ONLINE: &[u8] = b"Online";

/// The payload of the question who a device is, `Status 5`. No other question
/// has the same.
const WHO_IT_IS: &str = "5";

/// A state and its attributes.
type State = (&'static str, Attributes);

/// Whether there is a device at a topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Presence {
    /// There is one, which has said so.
    There,
    /// The last will says that there is none any more. That is what one device
    /// has left behind, and another one can have the same topic. And anybody can
    /// take away what the broker keeps while the device is there. So whoever is
    /// there is asked who it is, as often as a device that has just connected.
    InDoubt,
    /// Nobody has answered.
    Nobody,
}

/// A topic, and the device that is reached there.
pub struct Place {
    full_topic: FullTopic,
    /// Where the last will of the device is.
    last_will: String,
    presence: Presence,
    /// The device has taken its last will away, because it has another topic
    /// from now on. Nobody waits here for it to come back.
    has_moved: bool,
    /// What the device has said since it connected.
    device: Device,
    /// What it had said before, until it has introduced itself again.
    before: Option<Device>,
    /// Who was here last. A device that has connected again has to say who it
    /// is before the home hears anything of it.
    pub address: Option<MacAddress>,
    /// It has just connected, and is not asked anything until then.
    listens_from: Option<Instant>,
    /// What the home has of it.
    shown: BTreeMap<Output, Shown>,
    /// Who else has answered since it connected: other devices with this topic.
    others: BTreeSet<MacAddress>,
    /// Whether the log says that two devices have this topic.
    is_said_shared: bool,
    /// Whether the log says that nobody knows which device this is.
    is_said_nameless: bool,
}

/// An entity as the home has it.
struct Shown {
    own: OwnEntity,
    entity: NewEntity,
    /// What was reported last, since it has been available.
    state: Option<State>,
    /// Whether it was told something, and the device has said nothing since.
    is_told: bool,
}

impl Place {
    /// The place at `topic`, whose last will is on the topic `last_will`. Nobody
    /// is there yet.
    pub fn new(full_topic: &FullTopic, topic: &DeviceTopic, last_will: String) -> Self {
        Self {
            full_topic: full_topic.clone(),
            last_will,
            presence: Presence::Nobody,
            has_moved: false,
            device: Device::new(full_topic.clone(), topic.clone()),
            before: None,
            address: None,
            listens_from: None,
            shown: BTreeMap::new(),
            others: BTreeSet::new(),
            is_said_shared: false,
            is_said_nameless: false,
        }
    }

    /// Whether there is a device.
    pub fn is_there(&self) -> bool {
        self.presence == Presence::There
    }

    /// Who the device says it is, since it connected.
    pub const fn says_it_is(&self) -> Option<MacAddress> {
        self.device.address()
    }

    /// Whether no device is expected here: the one there was has another topic,
    /// or nobody knows which one it was. Somebody else may still answer.
    pub fn is_vacant(&self) -> bool {
        !self.is_there() && (self.has_moved || self.address.is_none())
    }

    /// Whether other devices have answered as well since it connected.
    fn is_shared(&self) -> bool {
        !self.others.is_empty()
    }

    /// Whether the device with this address is one of these others.
    pub fn is_shared_with(&self, address: MacAddress) -> bool {
        self.others.contains(&address)
    }

    /// Whether nobody is here, and nobody is expected.
    pub fn is_over(&self) -> bool {
        self.presence == Presence::Nobody && self.is_vacant()
    }

    /// There is a device, which has just connected. It listens from `from` on.
    pub fn starts(&mut self, from: Instant) {
        self.start_anew();
        self.presence = Presence::There;
        self.has_moved = false;
        self.listens_from = Some(from);
    }

    /// The device is asked for everything again, because messages are missing,
    /// or another one has answered in its place. The home keeps what it was told
    /// last until the device has answered. A state that goes and comes back
    /// would start automations.
    pub fn starts_over(&mut self, now: Instant) {
        self.starts(now);
        self.begin_to_ask();
    }

    /// Ask who is here, from `from` on.
    fn asks_who_is_here(&mut self, from: Instant) {
        self.start_anew();
        self.presence = Presence::InDoubt;
        self.listens_from = Some(from);
        self.begin_to_ask();
    }

    /// A [`Device`] has questions when it is online, and learns that from its
    /// messages.
    fn begin_to_ask(&mut self) {
        let online = self.full_topic.incoming(&self.last_will, ONLINE, true);
        if let Ok(online) = online {
            self.device.receive(&online);
        }
    }

    /// Nothing the device has said until now says how it is from now on.
    fn start_anew(&mut self) {
        let device = Device::new(self.full_topic.clone(), self.device.topic().clone());
        let before = std::mem::replace(&mut self.device, device);
        if before.is_ready() {
            // If it has introduced itself alone, it is not said any more.
            self.is_said_shared &= self.is_shared();
            self.before = Some(before);
        }
        self.others.clear();
        self.listens_from = None;
    }

    /// The last will says that the device has gone; `has_moved`, that it has
    /// another topic from now on. Whoever is here all the same is asked who it
    /// is, from `from` on.
    pub fn leaves(&mut self, home: &Home, has_moved: bool, from: Instant) -> Result<(), Refused> {
        self.note_unanswered(home);
        self.has_moved |= has_moved;
        self.asks_who_is_here(from);
        self.hide()
    }

    /// Take in what was said here just now, and return what it changes.
    pub fn hears(&mut self, message: &Incoming<'_>, now: Instant) -> Vec<Change> {
        if self.is_there() {
            for shown in self.shown.values_mut() {
                shown.is_told = false;
            }
            let changes = self.device.receive(message);
            if self.is_shared() || changes.contains(&Change::SharedTopic) {
                self.note_who_else(message);
            }
            return changes;
        }
        if self.presence == Presence::Nobody {
            self.asks_who_is_here(now);
        }
        self.device.receive(message);
        if self.device.address().is_none() && !message.introduces_a_device() {
            return Vec::new();
        }
        // There is one. What was said before can be from the one that has gone.
        self.starts(now);
        self.device.receive(message)
    }

    /// The device with this address is here now, or with `None` nobody knows
    /// which one is. If there was another one, the home cannot reach it here any
    /// more.
    pub fn is_taken_by(&mut self, address: Option<MacAddress>) -> Result<(), Refused> {
        let hidden = self.hide();
        self.shown.clear();
        self.before = None;
        self.address = address;
        hidden
    }

    /// The device that was here is at another topic now. If there is another one
    /// here, that is going to say who it is: it is asked from `from` on, unless
    /// it is being asked already.
    pub fn is_left(&mut self, from: Instant) -> Result<(), Refused> {
        if self.says_it_is().is_some() {
            self.asks_who_is_here(from);
        }
        self.is_taken_by(None)
    }

    /// The device as it has introduced itself last.
    fn introduced(&self) -> &Device {
        self.before.as_ref().unwrap_or(&self.device)
    }

    /// The kind of light `output` is, `None` if it cannot be dimmed.
    fn light(&self, output: Output) -> Option<LightKind> {
        let light = self.introduced().light()?;
        (light.output == output).then_some(light.kind)
    }

    /// When to ask the device something if it says nothing until then.
    pub fn next_moment(&self) -> Option<Instant> {
        self.listens_from.or_else(|| self.device.next_question_at())
    }

    /// What to ask the device now, `None` if there is nothing to ask or an
    /// answer may still come.
    pub fn ask(&mut self, now: Instant) -> Option<Outgoing> {
        if self.listens_from.is_some_and(|from| now < from) {
            return None;
        }
        self.listens_from = None;
        let question = self.device.next_question(now);
        if self.presence == Presence::InDoubt {
            let asks_who_it_is = |question: &Outgoing| question.payload == WHO_IT_IS;
            if !question.as_ref().is_none_or(asks_who_it_is) {
                // That was asked often enough, and the rest is for a device.
                self.start_anew();
                self.presence = Presence::Nobody;
                return None;
            }
            return question;
        }
        // One that has gone is not expected to answer.
        let is_done = self.is_there() && question.is_none() && self.next_moment().is_none();
        if is_done && self.device.address().is_none() && !self.is_said_nameless {
            self.is_said_nameless = true;
            tracing::warn!(
                target: "cave_home_devices",
                "the device with the topic `{}` does not say which device it is, by its MAC \
                 address, so your home cannot show it",
                self.topic()
            );
        }
        question
    }

    /// Two devices or more have answered who is here, one of them perhaps with
    /// `message`. A [`Device`] keeps the first of them only.
    fn note_who_else(&mut self, message: &Incoming<'_>) {
        let mut anybody = Device::new(self.full_topic.clone(), self.device.topic().clone());
        anybody.receive(message);
        let first = self.says_it_is();
        let other = anybody.address().filter(|other| first != Some(*other));
        // As many of them as the home has room for.
        if self.others.len() < MAX_DEVICES {
            self.others.extend(other);
        }
        if !self.is_said_shared {
            self.is_said_shared = true;
            tracing::warn!(
                target: "cave_home_devices",
                "two devices have the topic `{}`, so your home can show only one of them and \
                 cannot tell what is said by which; give each of them a topic of its own",
                self.topic()
            );
        }
    }

    /// The home has told `output` something. A device answers every command.
    pub fn has_told(&mut self, output: Output) {
        if let Some(shown) = self.shown.get_mut(&output) {
            shown.is_told = true;
        }
    }

    /// The device has gone, and what it was told last has probably not
    /// happened. The broker notices only after a while that a device has no
    /// power any more, and until then nobody can know that.
    fn note_unanswered(&mut self, home: &Home) {
        let mut told = Vec::new();
        for shown in self.shown.values_mut() {
            if let (true, Some(id)) = (std::mem::take(&mut shown.is_told), shown.own.id()) {
                let state = home.states().get(&id);
                let name = state.and_then(|state| one_line(&state.name()));
                told.push(format!("`{id}` ({})", name.unwrap_or_default()));
            }
        }
        if !told.is_empty() {
            tracing::warn!(
                target: "cave_home_devices",
                "the connection to {} was lost before it answered what it was told last, so that \
                 may not have happened; check that it has power",
                told.join(", ")
            );
        }
    }

    /// Its topic for the log. There can be nearly anything in it.
    fn topic(&self) -> String {
        one_line(self.device.topic().as_str()).unwrap_or_default()
    }

    /// Tell the home what the device has said. `changes` is what is new.
    pub fn show(
        &mut self,
        home: &Home,
        orders: &mpsc::Sender<Order>,
        changes: &[Change],
    ) -> Result<(), Refused> {
        let Some(address) = self.device.address().filter(|_| !changes.is_empty()) else {
            return Ok(());
        };
        if changes.contains(&Change::Address) {
            self.each_shown(|_, shown| shown.own.set_available(true))?;
        }
        if self.device.is_ready() {
            self.introduce(home, orders, address, changes.contains(&Change::Ready))?;
        }
        self.report()
    }

    /// Nobody can reach the device: the home shows it without a state.
    pub fn hide(&mut self) -> Result<(), Refused> {
        self.each_shown(|_, shown| {
            shown.state = None;
            shown.own.set_available(false)
        })
    }

    /// Have the home know the device as it is. `is_new`: it has introduced
    /// itself just now, for the first time since it connected.
    fn introduce(
        &mut self,
        home: &Home,
        orders: &mpsc::Sender<Order>,
        address: MacAddress,
        is_new: bool,
    ) -> Result<(), Refused> {
        self.before = None;
        let entities = entities(&self.device, address);
        // It can have been set up differently: what it is not any more goes.
        // With two devices at one topic it may be the other one that says so.
        let mut has_others = is_new && !self.is_shared();
        if has_others {
            self.shown.retain(|output, _| entities.contains_key(output));
        }
        for (output, entity) in entities {
            let shown = self.shown.get(&output);
            let is_other_kind = shown.is_some_and(|shown| shown.entity.domain != entity.domain);
            // A light that leaves its values out of a report is one all the
            // same, for as long as it is connected.
            let is_still_a_light = is_other_kind && entity.domain != LIGHT && !is_new;
            if is_still_a_light || shown.is_some_and(|shown| shown.entity == entity) {
                continue;
            }
            has_others |= is_other_kind;
            let outlet = Outlet {
                address,
                output,
                orders: orders.clone(),
            };
            let own = match home.add(entity.clone(), Some(Arc::new(outlet))) {
                Ok(own) => own,
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::error!(
                        target: "cave_home_devices",
                        "a device with Tasmota cannot be shown: {error} — start your home again, \
                         and update it if that does not help"
                    );
                    continue;
                }
            };
            unless_stopped(own.set_available(true))?;
            let before = self.shown.remove(&output);
            let before = before.filter(|shown| shown.own.id() == own.id());
            let state = before.and_then(|shown| shown.state);
            let shown = Shown {
                own,
                entity,
                state,
                is_told: false,
            };
            self.shown.insert(output, shown);
        }
        if has_others {
            self.remove_others(home, address)?;
        }
        Ok(())
    }

    /// Take out of the home what it knows of the device and the device has not
    /// got any more, also if that is from before the last start of the hub. The
    /// log says so, because there can be rules about it.
    fn remove_others(&self, home: &Home, address: MacAddress) -> Result<(), Refused> {
        let mut gone = Vec::new();
        for known in home.own_entities(PLATFORM) {
            let id = known.id();
            let is_shown = self.shown.values().any(|shown| shown.own.id() == id);
            if belongs_to(known.unique_id(), address) && !is_shown {
                unless_stopped(known.remove())?;
                gone.extend(id.map(|id| format!("`{id}`")));
            }
        }
        if !gone.is_empty() {
            tracing::warn!(
                target: "cave_home_devices",
                "the device with the topic `{}` has no {} any more, so your home has taken it out; \
                 if the device has it again, your home knows it again, with its name, its room and \
                 your rules",
                self.topic(),
                gone.join(", ")
            );
        }
        Ok(())
    }

    /// Report the state of every output that is another one than before.
    fn report(&mut self) -> Result<(), Refused> {
        let states: BTreeMap<Output, State> = self
            .device
            .outputs()
            .filter_map(|output| Some((output, self.state(output)?)))
            .collect();
        self.each_shown(|output, shown| match states.get(output) {
            Some(state) if shown.state.as_ref() != Some(state) => {
                shown.state = Some(state.clone());
                shown.own.report(state.0, state.1.clone())
            }
            _ => Ok(()),
        })
    }

    /// The state of `output`, `None` while it is not known.
    fn state(&self, output: Output) -> Option<State> {
        let shown = self.shown.get(&output)?;
        let attributes = |is_on: bool| {
            if shown.entity.domain == LIGHT {
                attributes(self.light(output), self.device.light(), is_on)
            } else {
                Attributes::new()
            }
        };
        let Some(is_on) = self.device.is_on(output) else {
            // It has said a word nobody understands: how it was is over, and
            // what it can do is not.
            let was_known = shown.state.is_some();
            return was_known.then(|| (UNKNOWN, attributes(false)));
        };
        Some((if is_on { "on" } else { "off" }, attributes(is_on)))
    }

    /// `tell` the home about every entity of the device. One that somebody has
    /// removed there is not shown any more. It is added again when the device
    /// has something new to say.
    fn each_shown(
        &mut self,
        mut tell: impl FnMut(&Output, &mut Shown) -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        let mut has_stopped = false;
        self.shown.retain(|output, shown| {
            let told = tell(output, shown);
            has_stopped |= told == Err(Refused::Stopped);
            told.is_ok()
        });
        if has_stopped {
            Err(Refused::Stopped)
        } else {
            Ok(())
        }
    }

    /// What to tell the device for `command`.
    ///
    /// # Errors
    /// [`ControlError::NotSupported`]: it has no such output, or `command` is for
    /// another kind of device.
    pub fn messages(
        &self,
        output: Output,
        command: &Command,
    ) -> Result<Vec<Outgoing>, ControlError> {
        let commands = match command {
            Command::TurnOff(_) => vec![Tell::Off(output)],
            // First how it is to be, so that it does not go on as it was
            // before. Then on, because a light can be set not to go on by
            // itself (`SetOption20`).
            Command::TurnOn(on) => {
                let mut commands = self.look(output, on)?;
                commands.push(Tell::On(output));
                commands
            }
            _ => return Err(ControlError::NotSupported),
        };
        let device = self.introduced();
        commands
            .into_iter()
            .map(|command| device.command(command))
            .collect::<Result<_, _>>()
            .map_err(|_| ControlError::NotSupported)
    }

    /// What to tell the light at `output` so that it is as `wanted` says. An
    /// output that is no light any more takes no notice of that.
    fn look(&self, output: Output, wanted: &TurnOn) -> Result<Vec<Tell>, ControlError> {
        let light = self.introduced().light();
        let Some(light) = light.filter(|light| light.output == output) else {
            return Ok(Vec::new());
        };
        let brightness = wanted.brightness.map(|value| percent(value.get()));
        // A color and the white lamp are told together with how bright they
        // are. A light keeps that while it is off.
        let or_as_it_is = || {
            let now = light.brightness.filter(|now| *now > 0);
            brightness.or(now).unwrap_or(100)
        };
        let color = match wanted.color {
            None => None,
            Some(Color::Kelvin(kelvin)) => Some(Tell::WhiteTemperature(mireds(kelvin))),
            Some(Color::Hs(hue, saturation)) => {
                return Ok(vec![Tell::Color {
                    color: on_the_wheel(hue, saturation),
                    brightness: or_as_it_is(),
                }]);
            }
            Some(Color::White) => return Ok(vec![Tell::White(or_as_it_is())]),
            // It has not said that it knows any of these.
            Some(Color::Xy(..) | Color::Rgb(..) | Color::Rgbw(..) | Color::Rgbww(..)) => {
                return Err(ControlError::NotSupported);
            }
        };
        let brightness = brightness.map(Tell::Brightness);
        Ok(brightness.into_iter().chain(color).collect())
    }
}

/// An error only if the home has stopped. If it does not know an entity any
/// more, somebody else has removed it.
fn unless_stopped(told: Result<(), Refused>) -> Result<(), Refused> {
    match told {
        Err(stopped @ Refused::Stopped) => Err(stopped),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::Place;
    use crate::tasmota::MAX_DEVICES;
    use cave_home_tasmota::FullTopic;
    use std::time::Instant;

    /// Somebody answers at one topic with another address each time. The place
    /// knows as many of these others as the home has room for.
    #[test]
    fn a_topic_knows_as_many_others_as_the_home_has_room_for()
    -> Result<(), Box<dyn std::error::Error>> {
        let full_topic = FullTopic::default();
        let topic = "stat/lamp/STATUS5";
        let lamp = full_topic.incoming(topic, b"{}", false)?.device().clone();
        let mut place = Place::new(&full_topic, &lamp, "tele/lamp/LWT".to_owned());
        let now = Instant::now();
        place.starts(now);
        // All of those for documents (RFC 9542, section 2.1.2).
        for number in 0..=u8::MAX {
            let answer = format!(r#"{{"StatusNET":{{"Mac":"00:00:5E:00:53:{number:02X}"}}}}"#);
            let answer = full_topic.incoming(topic, answer.as_bytes(), false)?;
            place.hears(&answer, now);
        }
        assert_eq!(place.others.len(), MAX_DEVICES);
        Ok(())
    }
}
