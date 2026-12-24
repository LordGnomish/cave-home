// SPDX-License-Identifier: Apache-2.0
//! The triggers of a rule, and of a step that waits for one.

use serde_json::Value as Json;

use crate::automation::plan::{At, Limit, PlannedTrigger, Side, Watched};
use crate::clock::{LAST_HOUR, LAST_MINUTE};
use crate::event_bus::{EVENT_STATE_REPORTED, MATCH_ALL};
use crate::state::valid_entity_id;

use super::calendars;
use super::cut;
use super::domains;
use super::findings::Read;
use super::nearest::nearest;
use super::places;
use super::problem::{Expected, NotYet, Part, ProblemKind};
use super::reader::{Asked, Given, Reader, Shape, Spot, only_once};
use super::values::{is_template, number};
use super::yaml::{Node, Value};

/// The kinds the engine reacts to.
const KINDS: [&str; 10] = [
    "state",
    "numeric_state",
    "time",
    "time_pattern",
    "event",
    "template",
    "sun",
    "zone",
    "homeassistant",
    "calendar",
];

/// The other general kinds of Home Assistant, which need parts of a home that
/// rules do not reach yet. Those with a dot are in [`domains`].
const OTHER_KINDS: [&str; 7] = [
    "mqtt",
    "webhook",
    "tag",
    "conversation",
    "geo_location",
    "persistent_notification",
    "device",
];

/// Events no rule here ever gets: the bus keeps the first from those who
/// listen to everything, the second is that everything itself, and nothing
/// sends the others, which <https://www.home-assistant.io/docs/configuration/events/>
/// describes. Whoever begins to send one of them takes it off the list.
const SILENT_EVENTS: [&str; 24] = [
    EVENT_STATE_REPORTED,
    MATCH_ALL,
    // Rules begin to look when these have been told, there as well as here.
    // `trigger: homeassistant` is for that moment.
    "homeassistant_start",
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

/// The fields that every trigger has. The others can stand under `options`.
const BASE: [&str; 6] = ["trigger", "platform", "id", "alias", "variables", "enabled"];

const STATE: Shape = Shape {
    part: Part::Trigger(Some("state")),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "entity_id",
        "attribute",
        "from",
        "not_from",
        "to",
        "not_to",
        "for",
    ],
    older: OLDER,
    no_effect: &["note"],
    not_yet: &[],
};

const NUMERIC_STATE: Shape = Shape {
    part: Part::Trigger(Some("numeric_state")),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "entity_id",
        "attribute",
        "value_template",
        "above",
        "below",
        "for",
    ],
    ..STATE
};

const TIME: Shape = Shape {
    part: Part::Trigger(Some("time")),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "at",
        "weekday",
    ],
    ..STATE
};

const TIME_PATTERN: Shape = Shape {
    part: Part::Trigger(Some("time_pattern")),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "hours",
        "minutes",
        "seconds",
    ],
    ..STATE
};

const EVENT: Shape = Shape {
    part: Part::Trigger(Some("event")),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "event_type",
        "event_data",
        "context",
    ],
    ..STATE
};

const TEMPLATE: Shape = Shape {
    part: Part::Trigger(Some("template")),
    fields: &[
        "trigger",
        "id",
        "alias",
        "variables",
        "enabled",
        "value_template",
        "for",
    ],
    ..STATE
};

const HOMEASSISTANT: Shape = Shape {
    part: Part::Trigger(Some("homeassistant")),
    fields: &["trigger", "id", "alias", "variables", "enabled", "event"],
    ..STATE
};

/// Where the time of an entity stands in the place of a time of day.
const HOUR_OF: Shape = Shape {
    part: Part::Hour,
    fields: &["entity_id", "offset"],
    older: &[],
    no_effect: &[],
    not_yet: &[],
};

/// The domains of entities whose state can be a limit
/// (`NUMERIC_STATE_THRESHOLD_SCHEMA`), and of those that say a time.
const WITH_NUMBERS: [&str; 4] = ["input_number", "number", "sensor", "zone"];
const WITH_TIMES: [&str; 2] = ["input_datetime", "sensor"];

/// The two limits of a number, those that are set.
pub(super) type Limits = (Option<Limit>, Option<Limit>);

/// Whether `text` is the id of an entity of one of `domains`.
pub(super) fn is_of(text: &str, domains: &[&str]) -> bool {
    let domain = text.trim().split_once('.').map(|(domain, _)| domain);
    valid_entity_id(text.trim()) && domain.is_some_and(|domain| domains.contains(&domain))
}

impl Reader<'_> {
    /// The triggers in `spot`, of which there has to be one. Those in lists
    /// inside the list are taken out of them, and those that are turned off
    /// left out, which changes no number of another one.
    pub(super) fn triggers(&mut self, spot: Spot<'_>) -> Vec<PlannedTrigger> {
        let (mut triggers, mut place) = (Vec::new(), 0);
        self.triggers_in(spot, &mut place, &mut triggers);
        triggers
    }

    fn triggers_in(
        &mut self,
        spot: Spot<'_>,
        place: &mut usize,
        triggers: &mut Vec<PlannedTrigger>,
    ) {
        for item in self.some_items(spot) {
            if !self.is_part(item, Part::Trigger(None)) {
                continue;
            }
            match &item.value {
                Value::Fields(fields) if fields.len() == 1 && fields[0].name == "triggers" => {
                    self.triggers_in((&fields[0]).into(), place, triggers);
                }
                _ => {
                    let idx = *place;
                    *place += 1;
                    // The problem is told, and the next trigger is read.
                    if !self.is_off(item) {
                        triggers.extend(self.trigger(item, idx).ok());
                    }
                }
            }
        }
    }

    fn trigger(&mut self, node: &Node, idx: usize) -> Read<PlannedTrigger> {
        let part = Part::Trigger(None);
        let Some(field) = node.field("trigger").or_else(|| node.field("platform")) else {
            return Err(self.no_kind(node, part, "trigger", &["trigger", "platform"]));
        };
        let spot = Spot::from(field);
        let kind = self.word(spot)?;
        let in_one = Some(kind).filter(|kind| KINDS.contains(kind));
        let in_one = in_one.and_then(|_| node.without_options(&BASE));
        let node = in_one.as_ref().unwrap_or(node);
        let shape = match kind {
            "state" => &STATE,
            "numeric_state" => &NUMERIC_STATE,
            "time" => &TIME,
            "time_pattern" => &TIME_PATTERN,
            "event" => &EVENT,
            "template" => &TEMPLATE,
            "homeassistant" => &HOMEASSISTANT,
            "sun" => &places::SUN_TRIGGER,
            "zone" => &places::ZONE_TRIGGER,
            "calendar" => &calendars::TRIGGER,
            "calendar.event_started" | "calendar.event_ended" => &calendars::EVENT_TRIGGER,
            kind if domains::trigger(kind).is_some() => &domains::TRIGGER,
            kind if OTHER_KINDS.contains(&kind) || valid_entity_id(kind) => {
                let kind = NotYet::Trigger(cut(kind));
                return Err(self.tell(spot.at, ProblemKind::NotYet(kind)));
            }
            kind => {
                let problem = ProblemKind::WrongWord {
                    field: "trigger",
                    word: cut(kind),
                    words: &KINDS,
                    nearest: nearest(kind, KINDS.into_iter().chain(OTHER_KINDS)),
                };
                return Err(self.tell(spot.at, problem));
            }
        };
        let given = self.given(node, shape);
        let id = given.get("id").map(|field| self.text(field.into()));
        let alias = given.get("alias").map(|field| self.text(field.into()));
        let variables = self.named(&given, "variables", Asked::InRun);
        let enabled = self.enabled(&given, Asked::Before);
        let watched = match shape.part {
            Part::Trigger(Some("state")) => self.state_trigger(&given),
            Part::Trigger(Some("numeric_state")) => self.numeric_state_trigger(&given),
            Part::Trigger(Some("time")) => self.time_trigger(&given),
            Part::Trigger(Some("time_pattern")) => self.time_pattern_trigger(&given),
            Part::Trigger(Some("event")) => self.event_trigger(&given),
            Part::Trigger(Some("homeassistant")) => self.homeassistant_trigger(&given),
            Part::Trigger(Some("sun")) => self.sun_trigger(&given),
            Part::Trigger(Some("zone")) => self.zone_trigger(&given),
            Part::Trigger(Some("calendar")) => self.calendar_trigger(&given),
            _ if kind.starts_with("calendar.") => self.calendar_event_trigger(&given, kind),
            Part::Trigger(Some("template")) => self.template_trigger(&given),
            _ => self.domain_trigger(&given),
        };
        let watched = watched?;
        Ok(PlannedTrigger {
            id: id.transpose()?.map(str::to_owned),
            idx,
            alias: alias.transpose()?.map(str::to_owned),
            variables: variables?,
            enabled: enabled?,
            watched,
        })
    }

    fn template_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        let lasting = self.lasting(given);
        let field = self.need(given, "value_template")?;
        let value_template = self.template(field.into(), "value_template", Asked::InRun)?;
        self.spend(given.at, 1)?;
        Ok(Watched::Template {
            value_template,
            lasting: lasting?,
        })
    }

    fn homeassistant_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        const WORDS: [&str; 2] = ["start", "shutdown"];
        let spot = Spot::from(self.need(given, "event")?);
        match self.word(spot)? {
            "start" => Ok(Watched::Homeassistant { is_stop: false }),
            "shutdown" => Ok(Watched::Homeassistant { is_stop: true }),
            word => {
                let problem = ProblemKind::WrongWord {
                    field: "event",
                    word: cut(word),
                    words: &WORDS,
                    nearest: nearest(word, WORDS),
                };
                Err(self.tell(spot.at, problem))
            }
        }
    }

    fn state_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        let entity_ids = self.need(given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let lasting = self.lasting(given);
        let attribute = given.get("attribute").map(|field| self.word(field.into()));
        let attribute = attribute.transpose()?.map(str::to_owned);
        let from = self.side(given, ("from", "not_from"), attribute.is_some());
        let to = self.side(given, ("to", "not_to"), attribute.is_some());
        let (entity_ids, from, to) = (entity_ids?, from?, to?);
        let count = |side: &Side| match side {
            Side::OneOf(states) | Side::NoneOf(states) => states.len(),
            Side::Unsaid | Side::Any => 1,
        };
        let pairs = entity_ids
            .len()
            .saturating_mul(count(&from))
            .saturating_mul(count(&to));
        self.spend(given.at, pairs)?;
        Ok(Watched::State {
            entity_ids,
            attribute,
            from,
            to,
            lasting: lasting?,
        })
    }

    /// The states on one side of a change: those that count, or those that do
    /// not. A field without a value is any state.
    fn side(
        &mut self,
        given: &Given<'_>,
        (is, is_not): (&'static str, &'static str),
        of_attribute: bool,
    ) -> Read<Side> {
        let (first, second) = (given.get(is), given.get(is_not));
        if let (Some(first), Some(second)) = (first, second) {
            let both = ProblemKind::Both {
                first: is,
                second: is_not,
            };
            return Err(self.tell(first.at.max(second.at), both));
        }
        let Some(field) = first.or(second) else {
            return Ok(Side::Unsaid);
        };
        let spot = Spot::from(field);
        if matches!(spot.node.value, Value::Nothing) {
            return Ok(Side::Any);
        }
        let states = if of_attribute {
            self.one_or_more(spot, |reader, spot| reader.json(spot, Asked::Never))?
        } else {
            self.states(spot)?.into_iter().map(Json::from).collect()
        };
        Ok(if first.is_some() {
            Side::OneOf(states)
        } else {
            Side::NoneOf(states)
        })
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

    fn numeric_state_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        let entity_ids = self.need(given, "entity_id");
        let entity_ids = entity_ids.and_then(|field| self.entity_ids(field.into()));
        let limits = self.limits(given);
        let lasting = self.lasting(given);
        let measured = self.measured(given);
        let (entity_ids, (above, below)) = (entity_ids?, limits?);
        let (attribute, value_template) = measured?;
        self.spend(given.at, entity_ids.len())?;
        Ok(Watched::NumericState {
            entity_ids,
            attribute,
            above,
            below,
            value_template,
            lasting: lasting?,
        })
    }

    /// The attribute whose number counts, and the template that calculates it.
    pub(super) fn measured(&mut self, given: &Given<'_>) -> Read<(Option<String>, Option<String>)> {
        let attribute = given.get("attribute").map(|field| self.word(field.into()));
        let template = given.get("value_template").map(|field| {
            self.with_variable("state", |reader| {
                reader.template(field.into(), "value_template", Asked::InRun)
            })
        });
        Ok((
            attribute.transpose()?.map(str::to_owned),
            template.transpose()?,
        ))
    }

    /// Each time in `at` is a trigger, on every day or on those of `weekday`.
    fn time_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        let at = self
            .need(given, "at")
            .and_then(|field| self.one_or_more(field.into(), Self::hour));
        let weekday = given.get("weekday");
        let weekday = weekday.map(|field| self.weekdays(field.into()));
        let (mut at, weekday) = (at?, weekday.transpose()?.unwrap_or_default());
        let mut seen = Vec::new();
        at.retain(|at| {
            let is_new = !seen.contains(at);
            seen.push(at.clone());
            is_new
        });
        self.spend(given.at, at.len())?;
        Ok(Watched::Time { at, weekday })
    }

    /// A time of day, an entity that says one, or a template that gives the
    /// one or the other.
    fn hour(&mut self, spot: Spot<'_>) -> Read<At> {
        match &spot.node.value {
            Value::Text { text, .. } if is_template(text) => {
                let text = self.template(spot, "at", Asked::Before)?;
                Ok(At::Text(text))
            }
            Value::Text { text, .. } if is_of(text, &WITH_TIMES) => Ok(At::Entity {
                entity_id: text.trim().to_ascii_lowercase(),
                offset: 0,
            }),
            Value::Fields(_) if spot.node.field("entity_id").is_some() => {
                let given = self.given(spot.node, &HOUR_OF);
                let id = Spot::from(self.need(&given, "entity_id")?);
                let entity_id = self.word(id)?.to_ascii_lowercase();
                if !is_of(&entity_id, &WITH_TIMES) {
                    let entity = NotYet::TimeOfEntity { field: "at" };
                    return Err(self.tell(id.at, ProblemKind::NotYet(entity)));
                }
                let offset = given.get("offset").map(|field| {
                    let offset = self.offset(field.into())?.whole_milliseconds();
                    Ok(i64::try_from(offset).unwrap_or(i64::MAX))
                });
                Ok(At::Entity {
                    entity_id,
                    offset: offset.transpose()?.unwrap_or_default(),
                })
            }
            _ => self.time_of_day(spot, "at").map(At::Text),
        }
    }

    fn time_pattern_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        self.need_one(given, &["hours", "minutes", "seconds"])?;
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
        Ok(Watched::TimePattern {
            hours,
            minutes,
            seconds,
        })
    }

    /// `above` and `below`, of which one has to be there, with a number
    /// between them.
    pub(super) fn limits(&mut self, given: &Given<'_>) -> Read<Limits> {
        let (above_field, below_field) = (given.get("above"), given.get("below"));
        if above_field.is_none() && below_field.is_none() {
            let part = given.part;
            return Err(self.tell(given.at, ProblemKind::NoLimit { part }));
        }
        let above = above_field.map(|field| self.limit(field.into()));
        let below = below_field.map(|field| self.limit(field.into()));
        let (above, below) = (above.transpose()?, below.transpose()?);
        if let (Some(Limit::Number(a)), Some(Limit::Number(b)), Some(first), Some(second)) =
            (&above, &below, above_field, below_field)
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

    fn limit(&mut self, spot: Spot<'_>) -> Read<Limit> {
        if let Value::Text { text, .. } = &spot.node.value {
            if number(text).is_none() && is_of(text, &WITH_NUMBERS) {
                return Ok(Limit::Entity(text.trim().to_ascii_lowercase()));
            }
        }
        self.number(spot).map(Limit::Number)
    }

    fn event_trigger(&mut self, given: &Given<'_>) -> Read<Watched> {
        let event_types = self.need(given, "event_type");
        let event_types = event_types.map(|field| self.event_names(field.into()));
        let mut block = |name: &str| {
            let spot = Spot::from(given.get(name)?);
            match &spot.node.value {
                Value::Nothing => None,
                Value::Fields(_) => Some(self.json(spot, Asked::Before)),
                _ => Some(Err(self.wrong(spot, Expected::Fields))),
            }
        };
        let event_data = block("event_data").transpose();
        let context = block("context").transpose();
        let event_types = event_types?;
        self.spend(given.at, event_types.len())?;
        Ok(Watched::Event {
            event_types,
            event_data: event_data?,
            context: context?,
        })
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
            let name = match &spot.node.value {
                Value::Text { text, .. } if is_template(text) => {
                    self.template(spot, "event_type", Asked::Before)
                }
                _ => self.word(spot).map(str::to_owned),
            };
            let Ok(name) = name else { continue };
            if SILENT_EVENTS.contains(&name.as_str()) {
                let event = NotYet::Event(name.clone());
                self.tell(spot.at, ProblemKind::NotYet(event));
            }
            names.push(name);
        }
        only_once(names)
    }
}
