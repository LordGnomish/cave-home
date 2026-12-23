// SPDX-License-Identifier: Apache-2.0
//! `input_button`: a button on the screen. Its state is when it was pressed
//! last, and a rule that watches it starts with every press.

use super::{
    Data, Done, Form, Helper, Kind, Saved, Service, Settings, UNKNOWN, attributes, nothing,
};
use crate::when::{Now, iso};

pub const KIND: Kind = Kind {
    domain: "input_button",
    form: Form::Named {
        article: "an",
        settings: &[],
        read: |_, _| Some(Settings::Button),
    },
    services: &[Service {
        name: "press",
        check: nothing,
        answers: false,
    }],
};

#[derive(Default)]
pub struct Button {
    pressed: Option<String>,
}

impl Helper for Button {
    fn shown(&self) -> Saved {
        Saved {
            state: self.pressed.clone().unwrap_or_else(|| UNKNOWN.to_owned()),
            attributes: attributes([]),
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        let pressed = saved.map(|saved| saved.state.clone());
        self.pressed = pressed.filter(|state| !matches!(state.as_str(), UNKNOWN | "unavailable"));
        Done::written()
    }

    fn change(&mut self, _settings: &Settings, _now: &Now) -> Done {
        Done::written()
    }

    fn serve(&mut self, _service: &str, _data: &Data, now: &Now) -> Result<Done, String> {
        self.pressed = Some(iso(now.moment));
        Ok(Done::written())
    }
}
