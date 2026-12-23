// SPDX-License-Identifier: Apache-2.0
//! A device that is getting known.

use crate::address::MacAddress;
use crate::light::Light;
use crate::message::{Incoming, Outgoing};
use crate::output::Output;
use crate::question::{Interview, Question, Turn};
use crate::report::Report;
use crate::text::given_name;
use crate::topic::{DeviceTopic, FullTopic};
use std::collections::BTreeMap;
use std::time::Instant;

/// How many friendly names a device has (documentation, Alexa).
const FRIENDLY_NAMES: u8 = 4;

/// One device, everything it has said about itself, and what to ask it next.
///
/// It knows what the device says, never what it was told: a command changes
/// nothing here, the answer to it does.
#[derive(Clone, Debug)]
pub struct Device {
    full_topic: FullTopic,
    topic: DeviceTopic,
    known: Known,
    /// What it was asked since it connected.
    interview: Interview,
}

/// What a message has changed. The new value is in the [`Device`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Another device has taken this topic. The one that was here is `was`;
    /// whether it is reached at another topic now is not known here. What was
    /// known belonged to it and is forgotten.
    Replaced {
        /// The address of the device that was here before.
        was: MacAddress,
    },
    /// Two devices have this topic. Both hear what is sent to one, and
    /// nobody can tell their messages apart until the household gives each a
    /// topic of its own. The one that answered first counts.
    SharedTopic,
    /// Its [`address`](Device::address) is known.
    Address,
    /// Whether it [`is_online`](Device::is_online).
    Online,
    /// Its [`name`](Device::name).
    Name,
    /// Its [`model`](Device::model).
    Model,
    /// Its [`firmware`](Device::firmware).
    Firmware,
    /// Which [`outputs`](Device::outputs) it has, or what one of them
    /// [is called](Device::output_name).
    Outputs,
    /// Whether this output [is on](Device::is_on).
    Output(Output),
    /// Its [`light`](Device::light): what it can do, or one of its values.
    Light,
    /// It [`is_ready`](Device::is_ready) to be shown in the home.
    Ready,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Known {
    online: Option<bool>,
    address: Option<MacAddress>,
    device_name: Option<String>,
    output_names: BTreeMap<Output, String>,
    model: Option<String>,
    /// The model that the broker has kept. It can be that of the device that
    /// had this topic before.
    kept_model: Option<String>,
    firmware: Option<String>,
    /// The last word of each output for its state, `None` if it was not to
    /// be read.
    outputs: BTreeMap<Output, Option<String>>,
    /// Whether these are all it has.
    has_all_outputs: bool,
    /// The household's own words for off and on.
    off_word: Option<String>,
    on_word: Option<String>,
    light: Option<Light>,
    uses_template: bool,
    ready: bool,
}

impl Device {
    /// The device that is reached at `topic`. Nothing else is known of it.
    #[must_use]
    pub fn new(full_topic: FullTopic, topic: DeviceTopic) -> Self {
        Self {
            full_topic,
            topic,
            known: Known::default(),
            interview: Interview::default(),
        }
    }

    /// Take in what a message says, and return what it has changed. A message
    /// of another device, one that cannot be read and one that says nothing
    /// new change nothing.
    ///
    /// What the broker has kept can be older than anything the device has
    /// said itself, so it answers no question. The last will counts all the
    /// same, and a state, a model and a version are used where nothing is
    /// known yet.
    pub fn receive(&mut self, message: &Incoming<'_>) -> Vec<Change> {
        if message.device != self.topic {
            return Vec::new();
        }
        let before = self.known.clone();
        let mut report = Report::read(message);
        self.note_connection(message, &report);
        let mut shared_topic = None;
        if message.retained {
            let mut kept = Known::default();
            kept.learn(report, false);
            self.known.fill_gaps(kept);
        } else {
            shared_topic = self.note_address(&mut report);
            let has_reported = self.interview.is_answered(Question::State);
            self.interview.note_answers(&report.answers);
            self.known.learn(report, has_reported);
        }
        self.known.ready |= self.is_introduced();
        let mut changes = changes(&before, &self.known);
        changes.extend(shared_topic);
        changes
    }

    /// What to ask the device now, `None` if there is nothing to ask at the
    /// moment.
    ///
    /// To be called after every message of the device, and in between when it
    /// is [time for it](Self::next_question_at): a question without an answer
    /// is repeated after a while, a limited number of times. `now` is the
    /// time of a clock that does not go back.
    ///
    /// There is one question at a time, and only for what the device has not
    /// said by itself since it connected. Behind the others it is asked once
    /// more who it is. A device says that it is there before it listens, so a
    /// second one with this topic can have missed the first question; by now
    /// it hears what is asked, and its answer is a [`Change::SharedTopic`].
    pub fn next_question(&mut self, now: Instant) -> Option<Outgoing> {
        if self.known.online != Some(true) {
            return None;
        }
        for question in self.questions() {
            match self.interview.turn(question, now) {
                Turn::Ask => return Some(self.ask(question)),
                Turn::Wait => return None,
                Turn::GiveUp => {}
            }
        }
        let is_known = self.known.address.is_some();
        let asks_once_more = is_known && self.interview.asks_once_more(Question::Address);
        asks_once_more.then(|| self.ask(Question::Address))
    }

    fn ask(&self, question: Question) -> Outgoing {
        let (name, payload) = question.command();
        self.message(&name, payload.to_owned())
    }

    /// When to ask for the [next question](Self::next_question) again if the
    /// device says nothing until then: when it has had its time for the last
    /// one. `None` if no answer is waited for.
    ///
    /// A hub looks at it after `next_question`. For all of its devices it
    /// needs one timer, set to the earliest of these moments, and none when
    /// there is none.
    #[must_use]
    pub fn next_question_at(&self) -> Option<Instant> {
        if self.known.online != Some(true) {
            return None;
        }
        self.questions()
            .first()
            .and_then(|question| self.interview.waits_until(*question))
    }

    /// The message that gives the device the command `name`.
    pub(crate) fn message(&self, name: &str, payload: String) -> Outgoing {
        Outgoing {
            topic: self.full_topic.command(&self.topic, name),
            payload,
        }
    }

    /// The open questions, the most important one first. Names come before
    /// the state, so that a device has its name when it becomes ready.
    fn questions(&self) -> Vec<Question> {
        let known = &self.known;
        let mut questions = vec![
            Question::Address,
            Question::DeviceName,
            Question::Status,
            Question::State,
        ];
        questions.extend(known.nameless_outputs().map(Question::OutputName));
        if known.has_a_word_nobody_knows() {
            questions.extend([Question::OffWord, Question::OnWord]);
        }
        questions.push(Question::Firmware);
        if known.uses_template && known.model.is_none() {
            questions.push(Question::Template);
        }
        questions.retain(|question| !self.interview.is_closed(*question));
        questions
    }

    /// Whether enough is known to show it, and nothing better will come soon:
    /// who it is, all of its outputs, and their names, or that it does not
    /// say them.
    fn is_introduced(&self) -> bool {
        let is_closed = |question| self.interview.is_closed(question);
        self.known.address.is_some()
            && self.known.has_all_outputs
            && is_closed(Question::DeviceName)
            && is_closed(Question::Status)
            && self
                .known
                .nameless_outputs()
                .all(|output| is_closed(Question::OutputName(output)))
    }

    /// Whether it is online: what its last will says, or that it is online
    /// because it has just said something.
    ///
    /// The Will of a connection that broke can come when the device is
    /// already back, and would make it look gone until it connects again. A
    /// message that was retained is no sign of life, and the last will itself
    /// is published by the broker. The last words before a sleep are none
    /// either.
    fn note_connection(&mut self, message: &Incoming<'_>, report: &Report) {
        let is_sign_of_life =
            !message.retained && !message.is_last_will() && !report.is_going_to_sleep;
        let online = if is_sign_of_life && self.known.online != Some(true) {
            Some(true)
        } else {
            report.online
        };
        if online == Some(true) {
            self.interview = Interview::default();
        }
        self.known.online = online.or(self.known.online);
        // Nothing can be done with a device that has not said who it is. If
        // it was only out of reach when it was asked, it gets another chance.
        if report.is_complete
            && self.known.address.is_none()
            && self.interview.is_given_up(Question::Address)
        {
            self.interview = Interview::default();
        }
    }

    /// Whether it is still the same device that speaks.
    ///
    /// A different address in the first answer since the device connected is
    /// that of another device. A second address after the first one is that of
    /// a second device: both have heard the question. It is taken out of the
    /// report then, and the first one stays.
    fn note_address(&mut self, report: &mut Report) -> Option<Change> {
        let is_new = report.address.is_some() && self.known.address.is_some();
        if !is_new || report.address == self.known.address {
            return None;
        }
        if self.interview.is_answered(Question::Address) {
            report.address = None;
            let was_noted = std::mem::replace(&mut self.interview.has_two_devices, true);
            return (!was_noted).then_some(Change::SharedTopic);
        }
        self.known = Known {
            online: self.known.online,
            ..Known::default()
        };
        self.interview = Interview::default();
        None
    }

    /// Where it is reached.
    #[must_use]
    pub const fn topic(&self) -> &DeviceTopic {
        &self.topic
    }

    /// Who it is, `None` until it has said so.
    #[must_use]
    pub const fn address(&self) -> Option<MacAddress> {
        self.known.address
    }

    /// Whether it is connected to the broker, `None` until something says so.
    #[must_use]
    pub const fn is_online(&self) -> Option<bool> {
        self.known.online
    }

    /// The name the household gave it, `None` if it has only the one that
    /// every device comes with.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.known.name()
    }

    /// What it is: the name of its module or of its template.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.known.model()
    }

    /// The version of its firmware.
    #[must_use]
    pub fn firmware(&self) -> Option<&str> {
        self.known.firmware.as_deref()
    }

    /// Whether it is known who it is, which outputs it has and what the
    /// household calls them, or that the device does not say so. A hub adds it
    /// to the home now, under its [`address`](Self::address).
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.known.ready
    }

    /// The outputs it has spoken of, by number. When it is
    /// [ready](Self::is_ready), these are all.
    pub fn outputs(&self) -> impl Iterator<Item = Output> {
        self.known.outputs.keys().copied()
    }

    /// The name the household gave this output.
    #[must_use]
    pub fn output_name(&self, output: Output) -> Option<&str> {
        self.known.output_name(output)
    }

    /// Whether this output is on, `None` if that is not known.
    #[must_use]
    pub fn is_on(&self, output: Output) -> Option<bool> {
        self.known.is_on(output)
    }

    /// Its light, `None` if it is not one as far as is known.
    #[must_use]
    pub fn light(&self) -> Option<Light> {
        self.known.light()
    }
}

impl Known {
    /// `has_reported`: not the first complete report since it connected.
    fn learn(&mut self, report: Report, has_reported: bool) {
        // A complete report has the light in it if there is one. The first
        // one after a start replaces what was known: the device may have been
        // set up differently.
        let is_replaced = report.is_complete && (report.light.is_empty() || !has_reported);
        let light = if is_replaced { None } else { self.light };
        self.light = report.light.after(light);

        if report.is_complete {
            self.outputs = report.outputs;
            self.has_all_outputs = true;
        } else {
            for (output, word) in report.outputs {
                let known = self.outputs.entry(output).or_default();
                *known = word.or_else(|| known.take());
            }
        }

        update(&mut self.address, report.address);
        update(&mut self.device_name, report.device_name);
        update(&mut self.model, report.model);
        update(&mut self.firmware, report.firmware);
        update(&mut self.off_word, report.off_word);
        update(&mut self.on_word, report.on_word);
        self.output_names.extend(report.output_names);
        self.uses_template = report.uses_template.unwrap_or(self.uses_template);
        if self.uses_template && self.model.is_none() {
            self.model = report.template;
        }
    }

    /// Take in what the broker has `kept`: a state, a model and a version,
    /// where nothing is known yet.
    ///
    /// Everything else is left to the device, which is asked for it: who it
    /// is, which outputs it has and what the household calls them.
    fn fill_gaps(&mut self, kept: Self) {
        if !self.has_all_outputs {
            for (output, word) in kept.outputs {
                self.outputs.entry(output).or_insert(word);
            }
            self.light = self.light.or(kept.light);
        }
        self.firmware = self.firmware.take().or(kept.firmware);
        update(&mut self.kept_model, kept.model);
    }

    /// The outputs that can have a name and have not said one.
    fn nameless_outputs(&self) -> impl Iterator<Item = Output> {
        let outputs = self.outputs.keys().copied();
        outputs.filter(|output| {
            *output != Output::FIRST
                && output.number() <= FRIENDLY_NAMES
                && !self.output_names.contains_key(output)
        })
    }

    /// Whether an output has a word for its state that is not to be
    /// understood.
    fn has_a_word_nobody_knows(&self) -> bool {
        self.outputs
            .iter()
            .any(|(output, word)| word.is_some() && self.is_on(*output).is_none())
    }

    fn model(&self) -> Option<&str> {
        self.model.as_deref().or(self.kept_model.as_deref())
    }

    /// The name of the device is that of its first output unless it has one
    /// of its own (documentation, Commands, `DeviceName`).
    fn name(&self) -> Option<&str> {
        let own = self.device_name.as_deref().and_then(given_name);
        own.or_else(|| self.output_name(Output::FIRST))
    }

    fn output_name(&self, output: Output) -> Option<&str> {
        self.output_names
            .get(&output)
            .and_then(|name| given_name(name))
    }

    fn is_on(&self, output: Output) -> Option<bool> {
        let word = self.outputs.get(&output)?.as_deref()?;
        let is_one_of = |words: [&str; 3]| words.iter().any(|one| one.eq_ignore_ascii_case(word));
        if self.on_word.as_deref() == Some(word) {
            Some(true)
        } else if self.off_word.as_deref() == Some(word) {
            Some(false)
        } else if is_one_of(["ON", "1", "true"]) {
            Some(true)
        } else if is_one_of(["OFF", "0", "false"]) {
            Some(false)
        } else {
            None
        }
    }

    fn light(&self) -> Option<Light> {
        let output = self.outputs.keys().next_back().copied();
        self.light.map(|light| Light {
            output: output.unwrap_or(light.output),
            ..light
        })
    }
}

/// What is `known` after something was `said`, or nothing.
fn update<T>(known: &mut Option<T>, said: Option<T>) {
    if said.is_some() {
        *known = said;
    }
}

/// What is different between two states of knowledge.
fn changes(before: &Known, after: &Known) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut note = |is_different: bool, change| {
        if is_different {
            changes.push(change);
        }
    };
    match before.address {
        Some(was) => note(after.address != Some(was), Change::Replaced { was }),
        None => note(after.address.is_some(), Change::Address),
    }
    note(before.online != after.online, Change::Online);
    note(before.name() != after.name(), Change::Name);
    note(before.model() != after.model(), Change::Model);
    note(before.firmware != after.firmware, Change::Firmware);
    let names = |known: &Known| -> Vec<(Output, Option<String>)> {
        let outputs = known.outputs.keys().chain(known.output_names.keys());
        outputs
            .map(|output| (*output, known.output_name(*output).map(str::to_owned)))
            .collect()
    };
    note(names(before) != names(after), Change::Outputs);
    for output in after.outputs.keys() {
        note(
            before.is_on(*output) != after.is_on(*output),
            Change::Output(*output),
        );
    }
    note(before.light() != after.light(), Change::Light);
    note(!before.ready && after.ready, Change::Ready);
    changes
}
