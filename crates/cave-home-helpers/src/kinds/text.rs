// SPDX-License-Identifier: Apache-2.0
//! `input_text`: a text a person writes.

use super::{Data, Done, Form, Helper, Kind, Saved, UNKNOWN, attributes, data, needed, service};
use crate::value;
use crate::when::Now;
use fancy_regex::{Regex, RegexBuilder};
use serde_json::json;

/// The longest state there is.
const LONGEST: i64 = 255;

/// How many steps back a pattern may take before a text does not fit it. For one
/// that a person has written for a short text it is far more than enough.
const STEPS_BACK: usize = 1_000_000;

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
            if let Some(pattern) = &settings.pattern {
                if search_for(pattern).is_none() {
                    let what = "`pattern` has to be a regular expression, and nobody can read \
                                this one";
                    found.tell(line("pattern"), what);
                }
            }
            if min > max {
                found.tell(
                    line("min"),
                    format!("`min` cannot be more than `max`, which is {max}"),
                );
            } else if settings
                .initial
                .as_ref()
                .is_some_and(|text| !settings.has_length_of(text))
            {
                let what = format!("`initial` has to have from {min} to {max} characters");
                found.tell(line("initial"), what);
            }
            (found.problems.len() == before).then_some(super::Settings::Text(settings))
        },
    },
    services: &[service!("set_value", ["value"], |given| {
        let value = needed(given, "value", "a text", value::text)?;
        Ok(data([("value", json!(value))]))
    })],
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// How many characters it has at least.
    min: i64,
    max: i64,
    /// What it is after every start; without it, what it was before.
    initial: Option<String>,
    unit: Option<String>,
    /// The regular expression that a text has to begin with.
    pattern: Option<String>,
    mode: &'static str,
}

impl Settings {
    fn has_length_of(&self, text: &str) -> bool {
        let length = i64::try_from(text.chars().count()).unwrap_or(i64::MAX);
        (self.min..=self.max).contains(&length)
    }

    /// Whether it can be `text`, or why not.
    fn check(&self, text: &str) -> Result<(), String> {
        if !self.has_length_of(text) {
            let Self { min, max, .. } = self;
            return Err(format!("it has to have from {min} to {max} characters"));
        }
        let pattern = self.pattern.as_deref().and_then(search_for);
        // One that takes too long to find out does not fit.
        let fits = |pattern: Regex| pattern.is_match(text).unwrap_or(false);
        let is_right = pattern.is_none_or(fits);
        is_right.then_some(()).ok_or_else(|| {
            let pattern = self.pattern.as_deref().unwrap_or_default();
            format!("it does not begin with what its pattern `{pattern}` asks for")
        })
    }

    /// `initial`, if it can be that.
    fn begins_with(&self) -> Option<String> {
        let initial = self.initial.clone()?;
        match self.check(&initial) {
            Ok(()) => Some(initial),
            Err(why) => {
                tracing::warn!(
                    target: "cave_home_helpers",
                    "the `initial` of a text was not taken: {why} — write one that fits, or take \
                     `initial` out"
                );
                None
            }
        }
    }
}

/// What finds `pattern` at the beginning of a text (`re.match`), if it is one.
fn search_for(pattern: &str) -> Option<Regex> {
    let build = |pattern: &str| {
        let mut builder = RegexBuilder::new(pattern);
        builder.backtrack_limit(STEPS_BACK).build().ok()
    };
    // By itself first: with brackets around it, more could be one.
    build(pattern)?;
    build(&format!(r"\A(?:{pattern})"))
}

pub struct Text {
    settings: Settings,
    text: Option<String>,
}

impl Text {
    pub const fn new(settings: Settings) -> Self {
        Self {
            text: None,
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
        let saved = saved.map(|saved| saved.state.clone());
        let saved = saved.filter(|text| self.settings.check(text).is_ok());
        self.text = self.settings.begins_with().or(saved);
        Done::written()
    }

    fn change(&mut self, settings: &super::Settings, _now: &Now) -> Done {
        if let super::Settings::Text(settings) = settings {
            self.settings = settings.clone();
        }
        let is_wrong = |text: &String| self.settings.check(text).is_err();
        if self.text.as_ref().is_some_and(is_wrong) {
            self.text = self.settings.begins_with();
        }
        Done::written()
    }

    fn serve(&mut self, _service: &str, data: &Data, _now: &Now) -> Result<Done, String> {
        let text = data.get("value").and_then(value::text).unwrap_or_default();
        if let Err(why) = self.settings.check(&text) {
            // In Home Assistant this is a line in the log and no error.
            tracing::warn!(
                target: "cave_home_helpers",
                "a text was not taken: {why} — it stays as it was"
            );
            return Ok(Done::default());
        }
        self.text = Some(text);
        Ok(Done::written())
    }
}
