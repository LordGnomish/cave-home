// SPDX-License-Identifier: Apache-2.0
//! `input_select`: one of several texts.

use super::{
    Data, Done, Form, Helper, Kind, Saved, Service, UNKNOWN, attributes, data, given, needed,
    nothing, only,
};
use crate::value;
use crate::when::Now;
use serde_json::{Value, json};

pub const KIND: Kind = Kind {
    domain: "input_select",
    form: Form::Named {
        article: "an",
        settings: &["options", "initial"],
        read: |block, found| {
            let before = found.problems.len();
            block.needs("options", found);
            let options = block.texts("options", found);
            let initial = block.text("initial", found);
            let line = |name| block.get(name).map_or(block.line, |(line, _)| line);
            if let Some(options) = &options {
                if options.is_empty() {
                    found.tell(line("options"), "`options` needs at least one text");
                } else if let Some(initial) = initial.as_ref().filter(|i| !options.contains(i)) {
                    let what =
                        format!("`initial` has to be one of the options, and `{initial}` is not");
                    found.tell(line("initial"), what);
                }
            }
            if found.problems.len() > before {
                return None;
            }
            Some(super::Settings::Select(Settings {
                options: each_once(&options?),
                initial,
            }))
        },
    },
    services: &[
        Service {
            name: "select_option",
            check: |given| {
                only(given, &["option"])?;
                let option = needed(given, "option", "a text", value::text)?;
                Ok(data([("option", json!(option))]))
            },
            answers: false,
        },
        Service {
            name: "select_first",
            check: nothing,
            answers: false,
        },
        Service {
            name: "select_last",
            check: nothing,
            answers: false,
        },
        Service {
            name: "select_next",
            check: cycle,
            answers: false,
        },
        Service {
            name: "select_previous",
            check: cycle,
            answers: false,
        },
        Service {
            name: "set_options",
            check: |given| {
                only(given, &["options"])?;
                let options = needed(given, "options", "a list of texts", |value| {
                    let options: Option<Vec<String>> = match value {
                        Value::Array(options) => options.iter().map(value::text).collect(),
                        one => value::text(one).map(|one| vec![one]),
                    };
                    options.filter(|options| !options.is_empty())
                })?;
                Ok(data([("options", json!(options))]))
            },
            answers: false,
        },
    ],
};

/// Whether the first option follows the last one.
fn cycle(data: &Data) -> Result<Data, String> {
    only(data, &["cycle"])?;
    let cycle = given(data, "cycle", "`true` or `false`", Value::as_bool)?.unwrap_or(true);
    Ok(super::data([("cycle", json!(cycle))]))
}

fn each_once(options: &[String]) -> Vec<String> {
    let mut once: Vec<String> = Vec::new();
    for option in options {
        if once.contains(option) {
            tracing::warn!(
                target: "cave_home_helpers",
                "the option `{option}` is there twice in an input_select and counts once"
            );
        } else {
            once.push(option.clone());
        }
    }
    once
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    options: Vec<String>,
    /// What it is after every start; without it, what it was before.
    initial: Option<String>,
}

pub struct Select {
    initial: Option<String>,
    /// Those of the file, or those that a service has set since.
    options: Vec<String>,
    chosen: Option<String>,
}

impl Select {
    pub fn new(settings: Settings) -> Self {
        Self {
            chosen: settings.initial.clone(),
            initial: settings.initial,
            options: settings.options,
        }
    }

    /// The option `steps` behind the one that is chosen.
    fn neighbour(&self, forward: bool, cycle: bool) -> Option<&String> {
        let last = self.options.len().checked_sub(1)?;
        // One that is gone counts as the first.
        let place = |chosen: &String| {
            let place = self.options.iter().position(|option| option == chosen);
            place.unwrap_or(0)
        };
        let index = match (self.chosen.as_ref().map(place), forward) {
            (None, true) => 0,
            (None, false) => last,
            (Some(at), true) if at == last => {
                if cycle {
                    0
                } else {
                    last
                }
            }
            (Some(at), true) => at + 1,
            (Some(0), false) => {
                if cycle {
                    last
                } else {
                    0
                }
            }
            (Some(at), false) => at - 1,
        };
        self.options.get(index)
    }
}

impl Helper for Select {
    fn shown(&self) -> Saved {
        // After a change in the file the option may be gone.
        let chosen = self.chosen.as_ref().filter(|c| self.options.contains(c));
        Saved {
            state: chosen.cloned().unwrap_or_else(|| UNKNOWN.to_owned()),
            attributes: attributes([("options", json!(self.options))]),
        }
    }

    fn begin(&mut self, saved: Option<&Saved>, _now: &Now) -> Done {
        if self.initial.is_none() {
            let saved = saved.map(|saved| &saved.state);
            let saved = saved.filter(|state| self.options.contains(state));
            self.chosen = saved.or_else(|| self.options.first()).cloned();
        }
        Done::written()
    }

    fn change(&mut self, settings: &super::Settings, _now: &Now) -> Done {
        if let super::Settings::Select(settings) = settings {
            self.initial.clone_from(&settings.initial);
            self.options.clone_from(&settings.options);
        }
        Done::written()
    }

    fn serve(&mut self, service: &str, data: &Data, _now: &Now) -> Result<Done, String> {
        let cycle = data.get("cycle").and_then(Value::as_bool).unwrap_or(true);
        match service {
            "select_first" => self.chosen = self.options.first().cloned(),
            "select_last" => self.chosen = self.options.last().cloned(),
            "select_next" => self.chosen = self.neighbour(true, cycle).cloned(),
            "select_previous" => self.chosen = self.neighbour(false, cycle).cloned(),
            "select_option" => {
                let option = data.get("option").and_then(value::text).unwrap_or_default();
                if !self.options.contains(&option) {
                    let options = self.options.join("`, `");
                    return Err(format!("`{option}` is none of its options: `{options}`"));
                }
                self.chosen = Some(option);
            }
            _ => {
                let options = data.get("options").and_then(Value::as_array);
                let options: Vec<String> = options
                    .into_iter()
                    .flatten()
                    .filter_map(value::text)
                    .collect();
                let twice = |(at, option): (usize, &String)| options[..at].contains(option);
                if options.iter().enumerate().any(twice) {
                    return Err("one of the options is there twice".to_owned());
                }
                self.options = options;
                if self
                    .chosen
                    .as_ref()
                    .is_none_or(|c| !self.options.contains(c))
                {
                    self.chosen = self.options.first().cloned();
                }
            }
        }
        Ok(Done::written())
    }
}
