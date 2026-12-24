// SPDX-License-Identifier: Apache-2.0
//! Triggers by what is in a calendar: `trigger: calendar`
//! (<https://www.home-assistant.io/docs/automation/trigger/#calendar-trigger>),
//! and `calendar.event_started` and `calendar.event_ended`, which do the same
//! for several calendars and those in a room.
//!
//! # Upstream: `homeassistant/components/calendar/trigger.py`

use crate::automation::plan::{Aim, Kind, Watched};

use super::findings::Read;
use super::problem::{Expected, Part};
use super::reader::{Given, Reader, Shape, Spot};
use super::triggers::is_of;
use super::yaml::Value;

pub(super) const TRIGGER: Shape = Shape {
    part: Part::Trigger(Some("calendar")),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "event",
        "entity_id",
        "offset",
    ],
    older: &[("platform", "trigger")],
    no_effect: &["note"],
    not_yet: &[],
};

pub(super) const EVENT_TRIGGER: Shape = Shape {
    part: Part::Trigger(None),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "target",
        "options",
    ],
    ..TRIGGER
};

const OPTIONS: Shape = Shape {
    part: Part::Options,
    fields: &["offset", "offset_type"],
    older: &[],
    no_effect: &[],
    not_yet: &[],
};

fn calendars() -> Vec<Kind> {
    vec![Kind {
        domain: "calendar".to_owned(),
        ..Kind::default()
    }]
}

impl Reader<'_> {
    pub(super) fn calendar_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        const EVENTS: [&str; 2] = ["start", "end"];
        let entity_id = self.need(given, "entity_id").and_then(|field| {
            let spot = Spot::from(field);
            match &spot.node.value {
                Value::Text { text, .. } if is_of(&text.to_ascii_lowercase(), &["calendar"]) => {
                    Ok(text.trim().to_ascii_lowercase())
                }
                _ => Err(self.wrong(spot, Expected::Calendar)),
            }
        });
        let is_end = self.second_of(given, "event", &EVENTS);
        let offset = self.calendar_offset(given);
        let (entity_id, is_end, offset) = (entity_id?, is_end?, offset?);
        self.spend(given.at, 1)?;
        Ok(Watched::Calendar {
            name: "calendar".to_owned(),
            aim: Aim {
                entity_ids: vec![entity_id],
                kinds: calendars(),
                ..Aim::default()
            },
            is_end,
            offset,
        })
    }

    /// The same for all calendars in `target`. Rules from before release 2026.12
    /// have the direction of the offset in a field of its own, `offset_type`.
    pub(super) fn calendar_event_trigger(
        &mut self,
        given: &Given<'_>,
        name: &str,
    ) -> Read<Watched> {
        const TYPES: [&str; 2] = ["after", "before"];
        let aim = self.target_of(given, calendars());
        let options = given.get("options").map(Spot::from);
        let options = options.filter(|spot| !matches!(spot.node.value, Value::Nothing));
        let offset = options.map_or(Ok(0), |spot| {
            if !matches!(spot.node.value, Value::Fields(_)) {
                return Err(self.wrong(spot, Expected::Fields));
            }
            let options = self.given(spot.node, &OPTIONS);
            let is_before = self.second_of(&options, "offset_type", &TYPES);
            let offset = self.calendar_offset(&options);
            Ok(if is_before? { -offset? } else { offset? })
        });
        let (aim, offset) = (aim?, offset?);
        self.spend(given.at, aim.entity_ids.len())?;
        Ok(Watched::Calendar {
            name: name.to_owned(),
            aim,
            is_end: name.ends_with("_ended"),
            offset,
        })
    }

    /// Whether the field `name` has the second of `words`. Without the field it
    /// is the first.
    fn second_of(
        &mut self,
        given: &Given<'_>,
        name: &'static str,
        words: &'static [&'static str; 2],
    ) -> Read<bool> {
        let Some(spot) = given.get(name).map(Spot::from) else {
            return Ok(false);
        };
        let word = self.word(spot)?;
        let place = words.iter().position(|known| *known == word);
        place
            .map(|place| place == 1)
            .ok_or_else(|| self.wrong_word(spot, name, word, words))
    }

    fn calendar_offset(&mut self, given: &Given<'_>) -> Read<i64> {
        let offset = given.get("offset").map(|field| self.offset(field.into()));
        let offset = offset.transpose()?.unwrap_or_default();
        Ok(i64::try_from(offset.whole_milliseconds()).unwrap_or(i64::MAX))
    }
}
