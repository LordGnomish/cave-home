// SPDX-License-Identifier: Apache-2.0
//! Something a device says so that a rule can begin, most often a press on a
//! button (`components/mqtt/device_trigger.py`, `components/mqtt/trigger.py`).
//!
//! In Home Assistant that is no thing of its own, only a choice in the editor
//! for rules. The rules of this home cannot choose it yet, and every other
//! button here is an event. So this is one, too: it says when it was pressed
//! last, and a rule can wait for it to change.

use super::{Around, Kind, Look, heard_if_there, worded};
use crate::fields::{Fields, Problem, needed};
use crate::moments::{self, Digits};
use crate::template::{Said, Template};
use minijinja::Value;

#[derive(Clone)]
pub struct Trigger {
    /// What happens: `button_short_press`.
    what: String,
    topic: String,
    /// The message that counts, `None` for every one.
    payload: Option<Template>,
    template: Option<Template>,
    last: Option<String>,
}

/// The text in the field `name` that has to be there.
fn text(fields: Fields<'_>, name: &'static str) -> Result<String, Problem> {
    needed(name, fields.text(name)?)
}

/// What a trigger is called and what tells it from others of its device: what
/// happens, and to which part.
pub fn names(fields: Fields<'_>) -> Result<(String, String), Problem> {
    let (what, part) = (text(fields, "type")?, text(fields, "subtype")?);
    let words = format!("{part} {what}").replace('_', " ");
    let mut letters = words.chars();
    let first = letters.next().map(char::to_uppercase);
    let name = first.into_iter().flatten().chain(letters).collect();
    Ok((name, format!("trigger {what} {part}")))
}

impl Kind for Trigger {
    const OWN_ATTRIBUTES: &'static [&'static str] = &["event_type", "event_types"];

    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        if text(fields, "automation_type")? != "trigger" {
            return Err(Problem::Value("automation_type"));
        }
        needed("device", fields.fields("device")?)?;
        let template = |name| match fields.text_or_null(name)? {
            Some(text) if !text.is_empty() => fields.template(name),
            _ => Ok(None),
        };
        Ok(Self {
            what: text(fields, "type")?,
            topic: needed("topic", fields.heard_on("topic")?)?,
            payload: template("payload")?,
            template: template("value_template")?,
            last: None,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        vec![(&self.topic, 0)]
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        // What was kept has happened before.
        if said.is_kept {
            return None;
        }
        if self.payload.is_some() {
            let nothing = Value::from(());
            let wanted = worded(self.payload.as_ref(), nothing, around, []).ok()?;
            let text = heard_if_there(self.template.as_ref(), said, around)?;
            if text.is_empty() || text != wanted {
                return None;
            }
        }
        self.last = Some(moments::write_utc(around.time, Digits::Three)?);
        Some(())
    }

    fn look(&self) -> Look {
        let last = self.last.as_ref();
        Look::new(last.cloned())
            .with("event_types", vec![self.what.clone()])
            .with("event_type", last.map(|_| self.what.clone()))
    }

    fn take_over(&mut self, before: &Self) {
        self.last.clone_from(&before.last);
    }
}
