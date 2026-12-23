// SPDX-License-Identifier: Apache-2.0
//! The triggers of a rule, and of a step that waits for one.

use crate::automation::Trigger;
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
const KINDS: [&str; 4] = ["state", "numeric_state", "event", "template"];

/// The other general kinds of Home Assistant. Nothing here looks at the clock
/// or says that the home starts, and the rest needs parts of a home that
/// rules do not reach yet. The kinds with a dot (`light.turned_on`) belong to
/// them as well.
const OTHER_KINDS: [&str; 13] = [
    "time",
    "time_pattern",
    "homeassistant",
    "sun",
    "zone",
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
/// sends the others.
const SILENT_EVENTS: [&str; 7] = [
    EVENT_STATE_REPORTED,
    MATCH_ALL,
    EVENT_HASS_START,
    EVENT_HASS_STOP,
    "homeassistant_started",
    "homeassistant_final_write",
    "homeassistant_close",
];

const OLDER: &[(&str, &str)] = &[("platform", "trigger")];
const NO_EFFECT: &[&str] = &["alias", "id"];

const STATE: Shape = Shape {
    part: Part::Trigger(Some("state")),
    fields: &["trigger", "entity_id", "from", "to", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[
        ("for", NotYet::Lasting),
        ("attribute", NotYet::Attribute),
        ("not_from", NotYet::Except { field: "not_from" }),
        ("not_to", NotYet::Except { field: "not_to" }),
        ("variables", NotYet::Variables),
    ],
};

const NUMERIC_STATE: Shape = Shape {
    part: Part::Trigger(Some("numeric_state")),
    fields: &["trigger", "entity_id", "above", "below", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[
        ("for", NotYet::Lasting),
        ("attribute", NotYet::Attribute),
        ("value_template", NotYet::CalculatedNumber),
        ("variables", NotYet::Variables),
    ],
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
    fields: &["trigger", "value_template", "enabled"],
    older: OLDER,
    no_effect: NO_EFFECT,
    not_yet: &[("for", NotYet::Lasting), ("variables", NotYet::Variables)],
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
            "event" => self.event_trigger(node, triggers),
            "template" => {
                let given = self.given(node, &TEMPLATE);
                let field = self.need(&given, "value_template")?;
                let value_template = self.template(field.into(), "value_template")?;
                self.spend(spot.at, 1)?;
                triggers.push(Trigger::Template { value_template });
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
        if node.field("attribute").is_some() {
            // `from` and `to` are values of the attribute then, of any kind.
            return Ok(());
        }
        let from = self.side(&given, "from");
        let to = self.side(&given, "to");
        let (entity_ids, from, to) = (entity_ids?, from?, to?);
        let pairs = entity_ids
            .len()
            .saturating_mul(from.len())
            .saturating_mul(to.len());
        self.spend(given.at, pairs)?;
        for entity_id in &entity_ids {
            for from in &from {
                for to in &to {
                    triggers.push(Trigger::State {
                        entity_id: entity_id.clone(),
                        from: from.clone(),
                        to: to.clone(),
                    });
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
        let Value::List(items) = &spot.node.value else {
            return Ok(vec![self.state(spot)?]);
        };
        if items.is_empty() {
            return Err(self.empty(spot));
        }
        let states = items
            .iter()
            .filter_map(|item| self.state(spot.item(item)).ok())
            .collect();
        Ok(only_once(states))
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
        let (entity_ids, (above, below)) = (entity_ids?, limits?);
        self.spend(given.at, entity_ids.len())?;
        triggers.extend(
            entity_ids
                .into_iter()
                .map(|entity_id| Trigger::NumericState {
                    entity_id,
                    above,
                    below,
                }),
        );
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
