// SPDX-License-Identifier: Apache-2.0
//! `input_boolean`: a switch that a person or a rule turns.

use super::{Data, Done, Form, Helper, Kind, Saved, Service, attributes, nothing};
use crate::when::Now;

pub const KIND: Kind = Kind {
    domain: "input_boolean",
    form: Form::Named {
        article: "an",
        settings: &["initial"],
        read: |block, found| {
            let before = found.problems.len();
            let initial = block.yes_or_no("initial", found);
            (found.problems.len() == before)
                .then_some(super::Settings::Boolean(Settings { initial }))
        },
    },
    services: &[
        Service {
            name: "turn_on",
            check: nothing,
            answers: false,
        },
        Service {
            name: "turn_off",
            check: nothing,
            answers: false,
        },
        Service {
            name: "toggle",
            check: nothing,
            answers: false,
        },
    ],
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// What it is after every start; without it, what it was before.
    initial: Option<bool>,
}

pub struct Switch {
    settings: Settings,
    is_on: bool,
}

impl Switch {
    pub fn new(settings: Settings) -> Self {
        Self {
            is_on: settings.initial.unwrap_or_default(),
            settings,
        }
    }
}

impl Helper for Switch {
    fn shown(&self) -> Saved {
        Saved {
            state: if self.is_on { "on" } else { "off" }.to_owned(),
            attributes: attributes([]),
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        if self.settings.initial.is_none() {
            self.is_on = saved.is_some_and(|saved| saved.state == "on");
        }
        Done::written()
    }

    fn change(&mut self, settings: &super::Settings, _now: &Now) -> Done {
        if let super::Settings::Boolean(settings) = settings {
            self.settings = settings.clone();
        }
        Done::written()
    }

    fn serve(&mut self, service: &str, _data: &Data, _now: &Now) -> Result<Done, String> {
        self.is_on = match service {
            "turn_on" => true,
            "turn_off" => false,
            _ => !self.is_on,
        };
        Ok(Done::written())
    }
}
