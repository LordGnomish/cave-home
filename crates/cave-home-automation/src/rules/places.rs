// SPDX-License-Identifier: Apache-2.0
//! Triggers and conditions by the sun and by where somebody is
//! (<https://www.home-assistant.io/docs/automation/trigger/#sun-trigger> and
//! `#zone-trigger`, <https://www.home-assistant.io/docs/scripts/conditions/>).

use serde_json::json;

use crate::automation::conditions::ConditionStateValue;
use crate::automation::places::{EVENT_ZONE_ENTERED, EVENT_ZONE_LEFT};
use crate::automation::{Condition, Trigger};
use crate::clock::{Horizon, SunTime};

use super::conditions::all_of;
use super::cut;
use super::findings::Read;
use super::nearest::nearest;
use super::problem::{Expected, NotYet, Part, ProblemKind};
use super::reader::{Given, Reader, Shape, Spot, only_once};
use super::values::{is_hours_or_minutes, milliseconds, seconds};
use super::yaml::{Node, Value};

const OLDER: &[(&str, &str)] = &[("platform", "trigger")];

const SUN_TRIGGER: Shape = Shape {
    part: Part::Trigger(Some("sun")),
    fields: &["trigger", "event", "offset", "enabled"],
    older: OLDER,
    no_effect: &["alias", "id"],
    not_yet: &[("variables", NotYet::Variables)],
};

const ZONE_TRIGGER: Shape = Shape {
    part: Part::Trigger(Some("zone")),
    fields: &["trigger", "entity_id", "zone", "event", "enabled"],
    older: OLDER,
    no_effect: &["alias", "id"],
    not_yet: &[("variables", NotYet::Variables)],
};

const SUN_CONDITION: Shape = Shape {
    part: Part::Condition(Some("sun")),
    fields: &[
        "condition",
        "after",
        "after_offset",
        "before",
        "before_offset",
        "enabled",
    ],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

const ZONE_CONDITION: Shape = Shape {
    part: Part::Condition(Some("zone")),
    fields: &["condition", "entity_id", "zone", "enabled"],
    older: &[],
    no_effect: &["alias"],
    not_yet: &[],
};

impl Reader<'_> {
    pub(super) fn sun_trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        let given = self.given(node, &SUN_TRIGGER);
        let time = self
            .need(&given, "event")
            .and_then(|_| self.sun_time(&given, "event", "offset"));
        self.spend(given.at, 1)?;
        if let Some(at) = time? {
            triggers.push(Trigger::Time { at });
        }
        Ok(())
    }

    /// Each of the entities that comes into the zone, or goes out of it.
    pub(super) fn zone_trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        const EVENTS: [&str; 2] = ["enter", "leave"];
        let given = self.given(node, &ZONE_TRIGGER);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let zone = self.need(&given, "zone").and_then(|field| {
            // Several zones are a condition, and not a trigger.
            let spot = Spot::from(field);
            match self.zones(spot)?.as_slice() {
                [zone] if !matches!(spot.node.value, Value::List(_)) => Ok(zone.clone()),
                _ => Err(self.wrong(spot, Expected::Zone)),
            }
        });
        let event = given.get("event").map(Spot::from);
        let event = event.map_or(Ok(EVENT_ZONE_ENTERED), |spot| match self.word(spot)? {
            "enter" => Ok(EVENT_ZONE_ENTERED),
            "leave" => Ok(EVENT_ZONE_LEFT),
            word => Err(self.wrong_word(spot, "event", word, &EVENTS)),
        });
        let (entity_ids, zone, event_type) = (entity_ids?, zone?, event?);
        self.spend(given.at, entity_ids.len())?;
        triggers.extend(entity_ids.iter().map(|entity_id| Trigger::Event {
            event_type: event_type.to_owned(),
            event_data: Some(json!({ "entity_id": entity_id, "zone": zone })),
        }));
        Ok(())
    }

    pub(super) fn sun_condition(&mut self, node: &Node) -> Read<Condition> {
        let given = self.given(node, &SUN_CONDITION);
        self.need_one(&given, &["after", "before"])?;
        let after = self.sun_time(&given, "after", "after_offset");
        let before = self.sun_time(&given, "before", "before_offset");
        Ok(Condition::Time {
            after: after?,
            before: before?,
        })
    }

    /// All of the entities have to be in one of the zones, each perhaps in
    /// another.
    pub(super) fn zone_condition(&mut self, node: &Node) -> Read<Condition> {
        let given = self.given(node, &ZONE_CONDITION);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let zones = self.need(&given, "zone");
        let zones = zones.and_then(|field| self.zones(field.into()));
        let (entity_ids, zones) = (entity_ids?, zones?);
        self.spend(given.at, entity_ids.len().saturating_mul(zones.len()))?;
        let conditions = entity_ids.into_iter().map(|entity_id| Condition::State {
            entity_id,
            state: ConditionStateValue::Inside {
                inside: zones.clone(),
            },
        });
        Ok(all_of(conditions.collect()))
    }

    /// `sunrise` or `sunset` in the field `name`, with what the field `offset`
    /// adds to it, in the words of the engine.
    fn sun_time(
        &mut self,
        given: &Given<'_>,
        name: &'static str,
        offset: &'static str,
    ) -> Read<Option<String>> {
        const EVENTS: [&str; 2] = [Horizon::Sunrise.name(), Horizon::Sunset.name()];
        let length = given.get(offset).map(|field| self.offset(field.into()));
        let Some(spot) = given.get(name).map(Spot::from) else {
            // Something is added to nothing.
            return length.map_or(Ok(None), |_| self.need(given, name).map(|_| None));
        };
        let word = self.word(spot)?;
        let horizon = match word.to_ascii_lowercase().as_str() {
            "sunrise" => Horizon::Sunrise,
            "sunset" => Horizon::Sunset,
            _ => return Err(self.wrong_word(spot, name, word, &EVENTS)),
        };
        let offset = length.transpose()?.unwrap_or_default();
        Ok(Some(SunTime { horizon, offset }.to_string()))
    }

    /// A duration that can have a minus in front.
    fn offset(&mut self, spot: Spot<'_>) -> Read<time::Duration> {
        let found = match &spot.node.value {
            Value::Text { text, plain } => {
                let text = text.trim();
                let length = text.strip_prefix(['-', '+']).unwrap_or(text);
                if *plain && is_hours_or_minutes(length) {
                    let text = cut(text);
                    return Err(self.tell(spot.at, ProblemKind::HoursOrMinutes { text }));
                }
                self.has_one_meaning(spot, text, *plain)?;
                let found = seconds(length).filter(|_| !length.starts_with(['-', '+']));
                found.map(|found| if text.starts_with('-') { -found } else { found })
            }
            Value::Fields(fields) if !fields.is_empty() => {
                Some(self.seconds(spot, Expected::Offset)?)
            }
            _ => None,
        };
        let found = found.ok_or_else(|| self.wrong(spot, Expected::Offset))?;
        let length = milliseconds(found.abs()).and_then(|length| i64::try_from(length).ok());
        let length = length.ok_or_else(|| self.tell(spot.at, ProblemKind::WaitTooLong))?;
        Ok(time::Duration::milliseconds(if found < 0.0 {
            -length
        } else {
            length
        }))
    }

    /// The ids of zones, one or several.
    fn zones(&mut self, spot: Spot<'_>) -> Read<Vec<String>> {
        let ids = self.one_or_more(spot, |reader, spot| {
            let (text, _) = reader.exact(spot, Expected::Zone)?;
            let ids: Vec<String> = text
                .split(',')
                .map(|id| id.trim().to_ascii_lowercase())
                .collect();
            let is_zone =
                |id: &String| id.starts_with("zone.") && crate::state::valid_entity_id(id);
            if ids.iter().all(is_zone) {
                Ok(ids)
            } else {
                Err(reader.wrong(spot, Expected::Zone))
            }
        })?;
        Ok(only_once(ids.concat()))
    }

    fn wrong_word(
        &mut self,
        spot: Spot<'_>,
        field: &'static str,
        word: &str,
        words: &'static [&'static str],
    ) -> super::findings::Told {
        let problem = ProblemKind::WrongWord {
            field,
            word: cut(word),
            words,
            nearest: nearest(word, words.iter().copied()),
        };
        self.tell(spot.at, problem)
    }
}
