// SPDX-License-Identifier: Apache-2.0
//! What to ask a device, and how often.
//!
//! A question can be lost: MQTT delivers nothing to a device that has not
//! subscribed yet, and the documentation does not say when a device does that
//! after it has announced itself. So a question without an answer is asked
//! again. The pauses grow, and there is an end to them.

use crate::output::Output;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// How often a question is asked while a device stays connected.
///
/// The six attempts are spread over 31 seconds, and the last one has another
/// 32 for its answer. A device that is looking for the time of day cannot be
/// reached for 30 seconds at a time (documentation, FAQ, "Device is often
/// unavailable").
const ATTEMPTS: u32 = 6;

/// The pause after the first attempt. Each further one is twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(1);

/// Something a device can be asked. All of them are commands that show a
/// setting or a state and change nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Question {
    /// Who it is.
    Address,
    DeviceName,
    /// The friendly names, and whether it is set up with a template.
    Status,
    /// Its outputs and its light: what the regular report says.
    State,
    OutputName(Output),
    /// The household's own words for off and on.
    OffWord,
    OnWord,
    Firmware,
    /// The name of its template.
    Template,
}

impl Question {
    /// The command and its payload. A command without one shows the current
    /// value (documentation, Commands).
    pub fn command(self) -> (String, &'static str) {
        let (command, payload) = match self {
            Self::Address => ("Status", "5"),
            Self::DeviceName => ("DeviceName", ""),
            Self::Status => ("Status", ""),
            Self::State => ("Status", "11"),
            Self::OutputName(output) => return (format!("FriendlyName{output}"), ""),
            Self::OffWord => ("StateText1", ""),
            Self::OnWord => ("StateText2", ""),
            Self::Firmware => ("Status", "2"),
            Self::Template => ("Template", ""),
        };
        (command.to_owned(), payload)
    }
}

/// The questions of one connection. The next connection begins a new one,
/// because the device may have been set up differently, or be another one.
#[derive(Clone, Debug, Default)]
pub struct Interview {
    asked: BTreeMap<Question, Asked>,
    answered: BTreeSet<Question>,
    given_up: BTreeSet<Question>,
    has_asked_once_more: bool,
    /// Whether two devices have answered.
    pub has_two_devices: bool,
}

#[derive(Clone, Copy, Debug)]
struct Asked {
    times: u32,
    /// Until when an answer is waited for.
    until: Instant,
}

/// What to do about a question at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Ask it now.
    Ask,
    /// Its answer may still come.
    Wait,
    /// It was asked often enough.
    GiveUp,
}

impl Interview {
    /// Whose turn it is. The answer [`Turn::Ask`] counts as an attempt.
    pub fn turn(&mut self, question: Question, now: Instant) -> Turn {
        let times = match self.asked.get(&question) {
            Some(asked) if now < asked.until => return Turn::Wait,
            Some(asked) if asked.times >= ATTEMPTS => {
                self.given_up.insert(question);
                return Turn::GiveUp;
            }
            Some(asked) => asked.times,
            None => 0,
        };
        let pause = FIRST_PAUSE * 2_u32.pow(times);
        self.asked.insert(
            question,
            Asked {
                times: times + 1,
                until: now + pause,
            },
        );
        Turn::Ask
    }

    /// Until when the answer to it is waited for, `None` if it was not asked.
    pub fn waits_until(&self, question: Question) -> Option<Instant> {
        self.asked.get(&question).map(|asked| asked.until)
    }

    /// Whether to ask a question that has its answer once more, for somebody
    /// else to hear it too: once, and not if it was asked often enough before.
    /// No answer is waited for.
    pub fn asks_once_more(&mut self, question: Question) -> bool {
        let times = self.asked.get(&question).map_or(0, |asked| asked.times);
        let asks = self.is_answered(question) && !self.has_asked_once_more && times < ATTEMPTS;
        self.has_asked_once_more |= asks;
        asks
    }

    pub fn note_answers(&mut self, questions: &[Question]) {
        self.answered.extend(questions);
    }

    pub fn is_answered(&self, question: Question) -> bool {
        self.answered.contains(&question)
    }

    pub fn is_given_up(&self, question: Question) -> bool {
        self.given_up.contains(&question)
    }

    /// Whether nothing more is to be done about it.
    pub fn is_closed(&self, question: Question) -> bool {
        self.is_answered(question) || self.is_given_up(question)
    }
}
