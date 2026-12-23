// SPDX-License-Identifier: Apache-2.0
//! A device that is getting known.

use crate::address::MacAddress;
use crate::light::Light;
use crate::message::Incoming;
use crate::output::Output;
use crate::report::Report;
use crate::text::given_name;
use crate::topic::DeviceTopic;
use std::collections::BTreeMap;

/// One device, and everything it has said about itself.
///
/// It knows what the device says, never what it was told: a command changes
/// nothing here, the answer to it does.
#[derive(Clone, Debug)]
pub struct Device {
    topic: DeviceTopic,
    known: Known,
    /// Whether it has sent a report about all of its outputs since it
    /// connected.
    has_reported: bool,
}

/// What a message has changed. The new value is in the [`Device`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Known {
    online: Option<bool>,
    address: Option<MacAddress>,
    device_name: Option<String>,
    output_names: BTreeMap<Output, String>,
    model: Option<String>,
    firmware: Option<String>,
    /// The last word of each output for its state, `None` if it was not to
    /// be read.
    outputs: BTreeMap<Output, Option<String>>,
    /// The household's own words for off and on.
    off_word: Option<String>,
    on_word: Option<String>,
    light: Option<Light>,
}

impl Device {
    /// The device that is reached at `topic`. Nothing else is known of it.
    #[must_use]
    pub fn new(topic: DeviceTopic) -> Self {
        Self {
            topic,
            known: Known::default(),
            has_reported: false,
        }
    }

    /// Take in what a message says, and return what it has changed. A message
    /// of another device, one that cannot be read and one that says nothing
    /// new change nothing.
    pub fn receive(&mut self, message: &Incoming<'_>) -> Vec<Change> {
        if message.device != self.topic {
            return Vec::new();
        }
        let before = self.known.clone();
        let report = Report::read(message);
        self.note_connection(message, &report);
        let is_complete = report.is_complete;
        self.known.learn(report, self.has_reported);
        self.has_reported |= is_complete;
        changes(&before, &self.known)
    }

    /// Whether it is online: what its last will says, or that it is online
    /// because it has just said something.
    ///
    /// The Will of a connection that broke can come when the device is
    /// already back, and would make it look gone until it connects again. A
    /// message that was retained is no sign of life, and the last will itself
    /// is published by the broker.
    fn note_connection(&mut self, message: &Incoming<'_>, report: &Report) {
        let is_alive =
            !message.retained && !message.is_last_will() && self.known.online != Some(true);
        let online = if is_alive { Some(true) } else { report.online };
        if online == Some(true) {
            self.has_reported = false;
        }
        self.known.online = online.or(self.known.online);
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

    /// What it is, `Sonoff Basic` for example.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.known.model.as_deref()
    }

    /// The version of its firmware.
    #[must_use]
    pub fn firmware(&self) -> Option<&str> {
        self.known.firmware.as_deref()
    }

    /// The outputs it has spoken of, by number.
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
    note(before.address != after.address, Change::Address);
    note(before.online != after.online, Change::Online);
    note(before.name() != after.name(), Change::Name);
    note(before.model != after.model, Change::Model);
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
    changes
}
