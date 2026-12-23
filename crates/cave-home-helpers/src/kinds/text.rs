// SPDX-License-Identifier: Apache-2.0
//! `input_text`: a text a person writes.

use super::{
    Data, Done, Form, Helper, Kind, Saved, Service, UNKNOWN, attributes, data, needed, only,
};
use crate::value;
use crate::when::Now;
use serde_json::json;

/// The longest state there is.
const LONGEST: i64 = 255;

pub const KIND: Kind = Kind {
    domain: "input_text",
    form: Form::Named {
        article: "an",
        settings: &[
            "min",
            "max",
            "initial",
            "unit_of_measurement",
            "pattern",
            "mode",
        ],
        read: |block, found| {
            let before = found.problems.len();
            let min = block.whole("min", (0, LONGEST), found).unwrap_or(0);
            let max = block.whole("max", (1, LONGEST), found).unwrap_or(100);
            let settings = Settings {
                min,
                max,
                initial: block.text("initial", found),
                unit: block.text("unit_of_measurement", found),
                pattern: block.text("pattern", found),
                mode: block
                    .one_of("mode", &["text", "password"], found)
                    .unwrap_or("text"),
            };
            let line = |name| block.get(name).map_or(block.line, |(line, _)| line);
            if min > max {
                found.tell(
                    line("min"),
                    format!("`min` cannot be more than `max`, which is {max}"),
                );
            } else if settings
                .initial
                .as_ref()
                .is_some_and(|text| !settings.takes(text))
            {
                let what = format!("`initial` has to have from {min} to {max} characters");
                found.tell(line("initial"), what);
            }
            (found.problems.len() == before).then_some(super::Settings::Text(settings))
        },
    },
    services: &[Service {
        name: "set_value",
        check: |given| {
            only(given, &["value"])?;
            let value = needed(given, "value", "a text", value::text)?;
            Ok(data([("value", json!(value))]))
        },
        answers: false,
    }],
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// How many characters it has at least.
    min: i64,
    max: i64,
    /// What it is after every start; without it, what it was before.
    initial: Option<String>,
    unit: Option<String>,
    /// For whoever shows a field to write in. As in Home Assistant, a service
    /// takes no notice of it.
    pattern: Option<String>,
    mode: &'static str,
}

impl Settings {
    fn takes(&self, text: &str) -> bool {
        let length = i64::try_from(text.chars().count()).unwrap_or(i64::MAX);
        (self.min..=self.max).contains(&length)
    }
}

pub struct Text {
    settings: Settings,
    text: Option<String>,
}

impl Text {
    pub fn new(settings: Settings) -> Self {
        Self {
            text: settings.initial.clone(),
            settings,
        }
    }
}

impl Helper for Text {
    fn shown(&self) -> Saved {
        let settings = &self.settings;
        let mut attributes = attributes([
            ("min", json!(settings.min)),
            ("max", json!(settings.max)),
            ("pattern", json!(settings.pattern)),
            ("mode", json!(settings.mode)),
        ]);
        if let Some(unit) = &settings.unit {
            attributes.insert("unit_of_measurement".to_owned(), json!(unit));
        }
        Saved {
            state: self.text.clone().unwrap_or_else(|| UNKNOWN.to_owned()),
            attributes,
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        if self.text.is_none() {
            let saved = saved.map(|saved| saved.state.clone());
            self.text = saved.filter(|text| self.settings.takes(text));
        }
        Done::written()
    }

    fn change(&mut self, settings: &super::Settings, _now: &Now) -> Done {
        if let super::Settings::Text(settings) = settings {
            self.settings = settings.clone();
        }
        Done::written()
    }

    fn serve(&mut self, _service: &str, data: &Data, _now: &Now) -> Result<Done, String> {
        let text = data.get("value").and_then(value::text).unwrap_or_default();
        let Settings { min, max, .. } = self.settings;
        if !self.settings.takes(&text) {
            // In Home Assistant this is a line in the log and no error.
            tracing::warn!(
                target: "cave_home_helpers",
                "a text was not taken: it has to have from {min} to {max} characters"
            );
            return Ok(Done::default());
        }
        self.text = Some(text);
        Ok(Done::written())
    }
}
