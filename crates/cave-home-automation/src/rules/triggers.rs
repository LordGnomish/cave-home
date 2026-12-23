// SPDX-License-Identifier: Apache-2.0
//! The triggers of a rule, and of a step that waits for one.

use crate::automation::Trigger;
use crate::clock::{LAST_HOUR, LAST_MINUTE};
use crate::event_bus::{EVENT_HASS_START, EVENT_HASS_STOP, EVENT_STATE_REPORTED, MATCH_ALL};
use crate::state::valid_entity_id;

use super::cut;
use super::findings::Read;
use super::nearest::nearest;
use super::problem::{Expected, NotYet, Part, ProblemKind};
use super::reader::{Given, Reader, Shape, Spot, only_once};
use super::values::number;
use super::yaml::{Node, Value};

/// The kinds the engine reacts to.
const KINDS: [&str; 8] = [
    "state",
    "numeric_state",
    "time",
    "time_pattern",
    "event",
    "template",
    "sun",
    "zone",
];

/// The other general kinds of Home Assistant. Nothing here says that the home
/// starts, and the rest needs parts of a home that rules do not reach yet. The
/// kinds with a dot (`light.turned_on`) belong to them as well.
const OTHER_KINDS: [&str; 9] = [
    "homeassistant",
    "mqtt",
    "webhook",
    "tag",
    "calendar",
    "conversation",
    "geo_location",
    "persistent_notification",
    "device",
];

/// Events no rule here ever gets: the bus keeps the first from those who
/// listen to everything, the second is that everything itself, and nothing
/// sends the others, which <https://www.home-assistant.io/docs/configuration/events/>
/// describes. Whoever begins to send one of them takes it off the list.
const SILENT_EVENTS: [&str; 25] = [
    EVENT_STATE_REPORTED,
    MATCH_ALL,
    EVENT_HASS_START,
    EVENT_HASS_STOP,
    "homeassistant_started",
    "homeassistant_final_write",
    "homeassistant_close",
    "area_registry_updated",
    "automation_reloaded",
    "category_registry_updated",
    "component_loaded",
    "core_config_updated",
    "data_entry_flow_progressed",
    "device_registry_updated",
    "entity_registry_updated",
    "floor_registry_updated",
    "label_registry_updated",
    "logbook_entry",
    "repairs_issue_registry_updated",
    "scene_reloaded",
    "script_started",
    "themes_updated",
    "user_added",
    "user_removed",
    "user_updated",
];

const OLDER: &[(&str, &str)] = &[("platform", "trigger")];
const NO_EFFECT: &[&str] = &["alias", "id"];

const STATE: Shape = Shape {
    part: Part::Trigger(Some("state")),
    fields: &["trigger", "entity_id", "from", "to", "for", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[
        ("attribute", NotYet::Attribute),
        ("not_from", NotYet::Except { field: "not_from" }),
        ("not_to", NotYet::Except { field: "not_to" }),
        ("variables", NotYet::Variables),
    ],
};

const NUMERIC_STATE: Shape = Shape {
    part: Part::Trigger(Some("numeric_state")),
    fields: &["trigger", "entity_id", "above", "below", "for", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[
        ("attribute", NotYet::Attribute),
        ("value_template", NotYet::CalculatedNumber),
        ("variables", NotYet::Variables),
    ],
};

const TIME: Shape = Shape {
    part: Part::Trigger(Some("time")),
    fields: &["trigger", "at", "weekday", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[("variables", NotYet::Variables)],
};

const TIME_PATTERN: Shape = Shape {
    part: Part::Trigger(Some("time_pattern")),
    fields: &["trigger", "hours", "minutes", "seconds", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[("variables", NotYet::Variables)],
};

const EVENT: Shape = Shape {
    part: Part::Trigger(Some("event")),
    fields: &["trigger", "event_type", "event_data", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[
        ("context", NotYet::Sender),
        ("variables", NotYet::Variables),
    ],
};

const TEMPLATE: Shape = Shape {
    part: Part::Trigger(Some("template")),
    fields: &["trigger", "value_template", "for", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[("variables", NotYet::Variables)],
};

/// The two limits of a number, those that are set.
pub(super) type Limits = (Option<f64>, Option<f64>);

impl Reader<'_> {
    /// The triggers in `spot`, of which there has to be one. One that names
    /// several entities or states becomes one for each, and those in lists
    /// inside the list are taken out of them.
    pub(super) fn triggers(&mut self, spot: Spot<'_>, triggers: &mut Vec<Trigger>) {
        for item in self.some_items(spot) {
            if !self.is_part(item, Part::Trigger(None)) || self.is_off(item) {
                continue;
            }
            match &item.value {
                Value::Fields(fields) if fields.len() == 1 && fields[0].name == "triggers" => {
                    self.triggers((&fields[0]).into(), triggers);
                }
                _ => {
                    // The problem is told, and the next trigger is read.
                    let _ = self.trigger(item, triggers);
                }
            }
        }
    }

    fn trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        let part = Part::Trigger(None);
        let Some(field) = node.field("trigger").or_else(|| node.field("platform")) else {
            self.no_kind(node, part, "trigger", &["trigger", "platform"]);
            return Ok(());
        };
        let spot = Spot::from(field);
        match self.word(spot)? {
            "state" => self.state_trigger(node, triggers),
            "numeric_state" => self.numeric_state_trigger(node, triggers),
            "time" => self.time_trigger(node, triggers),
            "time_pattern" => self.time_pattern_trigger(node, triggers),
            "event" => self.event_trigger(node, triggers),
            "sun" => self.sun_trigger(node, triggers),
            "zone" => self.zone_trigger(node, triggers),
            "template" => {
                let given = self.given(node, &TEMPLATE);
                let milliseconds = self.lasting(&given);
                let field = self.need(&given, "value_template")?;
                let value_template = self.template(field.into(), "value_template")?;
                self.spend(spot.at, 1)?;
                let trigger = Trigger::Template { value_template };
                triggers.push(that_lasts(trigger, milliseconds?));
                Ok(())
            }
            kind if OTHER_KINDS.contains(&kind) || valid_entity_id(kind) => {
                let kind = NotYet::Trigger(cut(kind));
                Err(self.tell(spot.at, ProblemKind::NotYet(kind)))
            }
            kind => {
                let problem = ProblemKind::WrongWord {
                    field: "trigger",
                    word: cut(kind),
                    words: &KINDS,
                    nearest: nearest(kind, KINDS.into_iter().chain(OTHER_KINDS)),
                };
                Err(self.tell(spot.at, problem))
            }
        }
    }

    fn state_trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        let given = self.given(node, &STATE);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let milliseconds = self.lasting(&given);
        if node.field("attribute").is_some() {
            // `from` and `to` are values of the attribute then, of any kind.
            return Ok(());
        }
        let from = self.side(&given, "from");
        let to = self.side(&given, "to");
        let (entity_ids, from, to) = (entity_ids?, from?, to?);
        let milliseconds = milliseconds?;
        let pairs = entity_ids
            .len()
            .saturating_mul(from.len())
            .saturating_mul(to.len());
        self.spend(given.at, pairs)?;
        for entity_id in &entity_ids {
            for from in &from {
                for to in &to {
                    let trigger = Trigger::State {
                        entity_id: entity_id.clone(),
                        from: from.clone(),
                        to: to.clone(),
                    };
                    triggers.push(that_lasts(trigger, milliseconds));
                }
            }
        }
        Ok(())
    }

    /// The states on one side of a change; `None` alone for every state.
    fn side(&mut self, given: &Given<'_>, field: &'static str) -> Read<Vec<Option<String>>> {
        let Some(spot) = given.get(field).map(Spot::from) else {
            return Ok(vec![None]);
        };
        if matches!(spot.node.value, Value::Nothing) {
            let any = NotYet::AnyState { field };
            return Err(self.tell(spot.at, ProblemKind::NotYet(any)));
        }
        Ok(self.states(spot)?.into_iter().map(Some).collect())
    }

    /// One state or several. `on` and `off` without quotes, which YAML 1.1
    /// reads as yes and no, are the states a person means by them.
    pub(super) fn states(&mut self, spot: Spot<'_>) -> Read<Vec<String>> {
        Ok(only_once(self.one_or_more(spot, Self::state)?))
    }

    fn state(&mut self, spot: Spot<'_>) -> Read<String> {
        let (text, plain) = self.exact(spot, Expected::State)?;
        match text {
            "on" | "On" | "ON" if plain => Ok("on".into()),
            "off" | "Off" | "OFF" if plain => Ok("off".into()),
            "true" | "True" | "TRUE" | "false" | "False" | "FALSE" | "yes" | "Yes" | "YES"
            | "no" | "No" | "NO"
                if plain =>
            {
                let text = text.to_owned();
                Err(self.tell(spot.at, ProblemKind::YesOrNoAsState { text }))
            }
            _ => Ok(text.to_owned()),
        }
    }

    fn numeric_state_trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        let given = self.given(node, &NUMERIC_STATE);
        let entity_ids = self.need(&given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let limits = self.limits(&given);
        let milliseconds = self.lasting(&given);
        let (entity_ids, (above, below), milliseconds) = (entity_ids?, limits?, milliseconds?);
        self.spend(given.at, entity_ids.len())?;
        triggers.extend(entity_ids.into_iter().map(|entity_id| {
            let trigger = Trigger::NumericState {
                entity_id,
                above,
                below,
            };
            that_lasts(trigger, milliseconds)
        }));
        Ok(())
    }

    /// Each time in `at` is a trigger, on every day or on those of `weekday`.
    fn time_trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        let given = self.given(node, &TIME);
        let times = self.need(&given, "at").and_then(|field| {
            self.one_or_more(field.into(), |reader, spot| reader.time_of_day(spot, "at"))
        });
        let weekday = given.get("weekday");
        let weekday = weekday.map(|field| self.weekdays(field.into()));
        let (times, weekday) = (only_once(times?), weekday.transpose()?);
        self.spend(given.at, times.len())?;
        triggers.extend(times.into_iter().map(|at| match weekday.clone() {
            Some(weekday) => Trigger::Weekly { at, weekday },
            None => Trigger::Time { at },
        }));
        Ok(())
    }

    fn time_pattern_trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        let given = self.given(node, &TIME_PATTERN);
        self.need_one(&given, &["hours", "minutes", "seconds"])?;
        let mut hand = |name, last| {
            let field = given.get(name);
            let pattern = field.map(|field| self.pattern(field.into(), last));
            pattern.transpose()
        };
        let hours = hand("hours", LAST_HOUR);
        let minutes = hand("minutes", LAST_MINUTE);
        let seconds = hand("seconds", LAST_MINUTE);
        let (hours, minutes, seconds) = (hours?, minutes?, seconds?);
        self.spend(given.at, 1)?;
        triggers.push(Trigger::TimePattern {
            hours,
            minutes,
            seconds,
        });
        Ok(())
    }

    /// `above` and `below`, of which one has to be there, with a number
    /// between them.
    pub(super) fn limits(&mut self, given: &Given<'_>) -> Read<Limits> {
        let (above_field, below_field) = (given.get("above"), given.get("below"));
        if above_field.is_none() && below_field.is_none() {
            let part = given.part;
            return Err(self.tell(given.at, ProblemKind::NoLimit { part }));
        }
        let above = above_field.map(|field| self.limit(field.into(), "above"));
        let below = below_field.map(|field| self.limit(field.into(), "below"));
        let (above, below) = (above.transpose()?, below.transpose()?);
        if let (Some(a), Some(b), Some(first), Some(second)) =
            (above, below, above_field, below_field)
        {
            if a >= b {
                let written = |node: &Node| match &node.value {
                    Value::Text { text, .. } => cut(text.trim()),
                    _ => String::new(),
                };
                let problem = ProblemKind::NothingBetween {
                    above: written(&first.value),
                    below: written(&second.value),
                };
                return Err(self.tell(first.at.max(second.at), problem));
            }
        }
        Ok((above, below))
    }

    fn limit(&mut self, spot: Spot<'_>, field: &'static str) -> Read<f64> {
        if let Value::Text { text, .. } = &spot.node.value {
            if number(text).is_none() && valid_entity_id(text.trim()) {
                let entity = NotYet::LimitOfEntity { field };
                return Err(self.tell(spot.at, ProblemKind::NotYet(entity)));
            }
        }
        self.number(spot)
    }

    fn event_trigger(&mut self, node: &Node, triggers: &mut Vec<Trigger>) -> Read<()> {
        let given = self.given(node, &EVENT);
        let names = self.need(&given, "event_type");
        let names = names.map(|field| self.event_names(field.into()));
        let event_data = given
            .get("event_data")
            .map(|field| self.event_data(field.into()))
            .transpose()?
            .flatten();
        let names = names?;
        self.spend(given.at, names.len())?;
        triggers.extend(names.into_iter().map(|event_type| Trigger::Event {
            event_type,
            event_data: event_data.clone(),
        }));
        Ok(())
    }

    fn event_names(&mut self, spot: Spot<'_>) -> Vec<String> {
        let mut names = Vec::new();
        if matches!(spot.node.value, Value::Nothing) {
            self.wrong(spot, Expected::Text);
            return names;
        }
        for item in self.some_items(spot) {
            let spot = match &spot.node.value {
                Value::List(_) => spot.item(item),
                _ => spot,
            };
            let Ok(name) = self.word(spot) else { continue };
            if SILENT_EVENTS.contains(&name) {
                let event = NotYet::Event(name.to_owned());
                self.tell(spot.at, ProblemKind::NotYet(event));
            }
            names.push(name.to_owned());
        }
        only_once(names)
    }

    /// What an event has to bring along. A list there means one of several
    /// values or the whole list, by what stands next to it; the engine knows
    /// neither.
    fn event_data(&mut self, spot: Spot<'_>) -> Read<Option<serde_json::Value>> {
        if matches!(spot.node.value, Value::Nothing) {
            return Ok(None);
        }
        let Value::Fields(fields) = &spot.node.value else {
            return Err(self.wrong(spot, Expected::Fields));
        };
        let mut inside: Vec<Spot<'_>> = fields.iter().map(Spot::from).collect();
        while let Some(next) = inside.pop() {
            match &next.node.value {
                Value::List(_) => {
                    let list = ProblemKind::NotYet(NotYet::ListInEventData);
                    return Err(self.tell(next.at, list));
                }
                Value::Fields(fields) => inside.extend(fields.iter().map(Spot::from)),
                _ => {}
            }
        }
        self.json(spot).map(Some)
    }
}

/// `trigger`, once it has lasted for `milliseconds`, if that is any time at
/// all.
fn that_lasts(trigger: Trigger, milliseconds: u64) -> Trigger {
    if milliseconds == 0 {
        return trigger;
    }
    Trigger::Lasting {
        trigger: Box::new(trigger),
        milliseconds,
    }
}
