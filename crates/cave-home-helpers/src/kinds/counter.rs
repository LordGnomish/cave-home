// SPDX-License-Identifier: Apache-2.0
//! `counter`: a whole number that goes up and down by steps.

use super::{
    Data, Done, Form, Helper, Kind, Saved, Service, attributes, data, needed, nothing, only,
};
use crate::value;
use crate::when::Now;
use crate::yaml::Value;
use serde_json::json;

/// From nought on.
const COUNT: (i64, i64) = (0, i64::MAX);
const ANY: (i64, i64) = (i64::MIN, i64::MAX);

pub const KIND: Kind = Kind {
    domain: "counter",
    form: Form::Named {
        article: "a",
        settings: &["initial", "minimum", "maximum", "restore", "step"],
        read: |block, found| {
            let before = found.problems.len();
            // `maximum:` with nothing behind it is none.
            let mut limit = |name| {
                let is_none = |node: &crate::yaml::Node| matches!(node.value, Value::Nothing);
                let is_there = block.get(name).is_some_and(|(_, node)| !is_none(node));
                is_there.then(|| block.whole(name, ANY, found)).flatten()
            };
            let (minimum, maximum) = (limit("minimum"), limit("maximum"));
            let settings = Settings {
                initial: block.whole("initial", COUNT, found).unwrap_or(0),
                step: block.whole("step", COUNT, found).unwrap_or(1),
                restore: block.yes_or_no("restore", found).unwrap_or(true),
                minimum,
                maximum,
            };
            (found.problems.len() == before).then_some(super::Settings::Counter(settings))
        },
    },
    services: &[
        Service {
            name: "increment",
            check: nothing,
            answers: false,
        },
        Service {
            name: "decrement",
            check: nothing,
            answers: false,
        },
        Service {
            name: "reset",
            check: nothing,
            answers: false,
        },
        Service {
            name: "set_value",
            check: |given| {
                only(given, &["value"])?;
                let read = |value: &_| value::whole(value).filter(|number| *number >= 0);
                let value = needed(given, "value", "a whole number from 0 on", read)?;
                Ok(data([("value", json!(value))]))
            },
            answers: false,
        },
    ],
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    initial: i64,
    step: i64,
    restore: bool,
    minimum: Option<i64>,
    maximum: Option<i64>,
}

impl Settings {
    /// `count`, or the limit it is beyond.
    fn within(&self, count: i64) -> i64 {
        let count = self.minimum.map_or(count, |minimum| count.max(minimum));
        self.maximum.map_or(count, |maximum| count.min(maximum))
    }
}

pub struct Counter {
    settings: Settings,
    count: i64,
}

impl Counter {
    pub const fn new(settings: Settings) -> Self {
        Self {
            count: settings.initial,
            settings,
        }
    }
}

impl Helper for Counter {
    fn shown(&self) -> Saved {
        let Settings {
            initial,
            step,
            minimum,
            maximum,
            ..
        } = self.settings;
        let mut attributes = attributes([("initial", json!(initial)), ("step", json!(step))]);
        for (name, limit) in [("minimum", minimum), ("maximum", maximum)] {
            if let Some(limit) = limit {
                attributes.insert(name.to_owned(), json!(limit));
            }
        }
        Saved {
            state: self.count.to_string(),
            attributes,
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        let saved = saved.filter(|_| self.settings.restore);
        if let Some(count) = saved.and_then(|saved| saved.state.parse().ok()) {
            self.count = self.settings.within(count);
        }
        Done::written()
    }

    fn change(&mut self, settings: &super::Settings, _now: &Now) -> Done {
        if let super::Settings::Counter(settings) = settings {
            self.settings = settings.clone();
        }
        self.count = self.settings.within(self.count);
        Done::written()
    }

    fn serve(&mut self, service: &str, data: &Data, _now: &Now) -> Result<Done, String> {
        let Settings {
            step,
            minimum,
            maximum,
            ..
        } = self.settings;
        let count = match service {
            "increment" => self.count.saturating_add(step),
            "decrement" => self.count.saturating_sub(step),
            "reset" => self.settings.initial,
            _ => {
                let count = data.get("value").and_then(value::whole).unwrap_or_default();
                if let Some(maximum) = maximum.filter(|maximum| count > *maximum) {
                    return Err(format!("{count} is more than {maximum}, its maximum"));
                }
                if let Some(minimum) = minimum.filter(|minimum| count < *minimum) {
                    return Err(format!("{count} is less than {minimum}, its minimum"));
                }
                if count.checked_rem(step) != Some(0) {
                    return Err(format!("{count} cannot be reached in steps of {step}"));
                }
                count
            }
        };
        self.count = self.settings.within(count);
        Ok(Done::written())
    }
}
