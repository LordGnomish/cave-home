// SPDX-License-Identifier: Apache-2.0
//! Something that happens and is over: a press, a ring
//! (`components/mqtt/event.py`, `components/event/__init__.py`).

use super::{Around, Kind, Look, NOTHING, heard_if_there};
use crate::fields::{Fields, Problem, needed};
use crate::moments::{self, Digits};
use crate::template::{Said, Template};
use crate::weight::{Room, is_of_a_password};
use crate::{classes, text};
use serde_json::{Map, Value};

/// The most bytes of what a device says about one event.
const LONGEST: usize = 16 * 1024;

#[derive(Clone)]
pub struct Event {
    class: Option<&'static str>,
    types: Vec<String>,
    state_topic: String,
    template: Option<Template>,
    last: Option<Happened>,
}

/// What has happened last.
#[derive(Clone)]
struct Happened {
    at: String,
    what: String,
    more: Map<String, Value>,
}

impl Kind for Event {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["event_type", "event_types"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        if fields.get("device_class").is_some_and(Value::is_null) {
            return Err(Problem::Value("device_class"));
        }
        Ok(Self {
            class: fields.one_of("device_class", &classes::EVENT)?,
            types: needed("event_types", fields.texts("event_types")?)?,
            state_topic: needed("state_topic", fields.heard_on("state_topic")?)?,
            template: fields.template("value_template")?,
            last: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        vec![(&self.state_topic, 0)]
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        // What was kept has happened before.
        if said.is_kept {
            return None;
        }
        let text = heard_if_there(self.template.as_ref(), said, around)?;
        if matches!(&*text, "" | NOTHING | "{}") || text.len() > LONGEST {
            return None;
        }
        let mut more: Map<String, Value> = serde_json::from_str(&text).ok()?;
        let what = text::json(&more.remove("event_type")?)?;
        more.retain(|name, value| !is_of_a_password(name, value));
        if !self.types.contains(&what) || !Room::new().takes_all(&more) {
            return None;
        }
        self.last = Some(Happened {
            at: moments::write_utc(around.time, Digits::Three)?,
            what,
            more,
        });
        Some(())
    }

    fn look(&self) -> Look {
        let last = self.last.as_ref();
        let mut look = Look::new(last.map(|last| &*last.at));
        for (name, value) in last.iter().flat_map(|last| &last.more) {
            look = look.with(name, value.clone());
        }
        look.with("event_types", self.types.clone())
            .with("event_type", last.map(|last| last.what.clone()))
            .with_some("device_class", self.class)
    }

    fn take_over(&mut self, before: &Self) {
        self.last.clone_from(&before.last);
    }
}
