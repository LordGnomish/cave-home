// SPDX-License-Identifier: Apache-2.0
//! What the rules of a file name and the home does not have.
//!
//! The reader of the file cannot tell a slip from a name: only the home knows
//! which entities and rooms there are, and what it can do. One of them may come
//! later, and the rule works from then on. An action that is not there, or that
//! does not take what the rule gives it, ends the rule at that step, each time
//! and without a word to the household. So all of that is said when the home
//! begins to follow the rules.
//!
//! One thing shows without a home: `light.toggle` is for lights, and for a lamp
//! that is a `switch` it does nothing.

use crate::log::one_line;
use cave_home_automation::automation::{Action, Condition, Trigger};
use cave_home_automation::rules::{Rule, RuleName};
use cave_home_automation::service::Service;
use cave_home_automation::state::valid_entity_id;
use cave_home_hub::{Areas, HassError, Home, SupportsResponse};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

/// The kinds of entities whose actions are for themselves alone, as in Home
/// Assistant (`Platform` in `const.py` and the helpers). A group is for
/// everything in it.
const KINDS: [&str; 38] = [
    "alarm_control_panel",
    "automation",
    "button",
    "calendar",
    "camera",
    "climate",
    "counter",
    "cover",
    "date",
    "datetime",
    "fan",
    "humidifier",
    "input_boolean",
    "input_button",
    "input_datetime",
    "input_number",
    "input_select",
    "input_text",
    "lawn_mower",
    "light",
    "lock",
    "media_player",
    "number",
    "remote",
    "scene",
    "schedule",
    "script",
    "select",
    "siren",
    "switch",
    "text",
    "time",
    "timer",
    "todo",
    "update",
    "vacuum",
    "valve",
    "water_heater",
];

/// Those that `homeassistant.toggle` and its two relatives switch.
const SWITCHED: [&str; 7] = [
    "fan",
    "humidifier",
    "input_boolean",
    "light",
    "remote",
    "siren",
    "switch",
];

/// The domain of those three, which pass on what they are told to the action of
/// that name of each kind.
const GENERAL: &str = "homeassistant";

/// The fields that say whom an action is for.
const TARGET: [&str; 5] = ["area_id", "device_id", "entity_id", "floor_id", "label_id"];

/// Something the home does not have, and who names it.
pub(super) struct Missing {
    /// The first rule that does, and the line it begins in.
    rule: RuleName,
    line: usize,
    /// How many others there are.
    others: usize,
    what: String,
}

impl Missing {
    /// The line of the text, and what stands behind it in a message.
    pub(super) fn line_and_rest(&self) -> (usize, String) {
        let others = match self.others {
            0 => String::new(),
            1 => " and 1 more rule".to_owned(),
            others => format!(" and {others} more rules"),
        };
        let rest = format!(", {}{others}: {}", self.rule, self.what);
        (self.line, rest)
    }
}

/// What `rules` name and `home` does not have, each thing once, in the order
/// of the rules. A rule that is turned off does nothing, and so it lacks
/// nothing.
pub(super) fn in_home(home: &Home, rules: &[Rule]) -> Vec<Missing> {
    let entities = home.entities().list().into_iter();
    // Those of the rules are in no list of devices.
    let others = home.states().all(Some("automation")).into_iter();
    let others = others.map(|state| state.entity_id);
    let known = Known {
        entities: entities
            .map(|entity| entity.entity_id)
            .chain(others)
            .collect(),
        rooms: Some(home.areas()),
        actions: home.services().services(),
    };
    of(Some(&known), rules)
}

/// What does nothing in `rules`, whatever a home has.
pub(super) fn in_every_home(rules: &[Rule]) -> Vec<Missing> {
    of(None, rules)
}

fn of(home: Option<&Known<'_>>, rules: &[Rule]) -> Vec<Missing> {
    let mut missing: Vec<Missing> = Vec::new();
    // Where each of them is in the list.
    let mut places: HashMap<String, usize> = HashMap::new();
    for (index, rule) in rules.iter().enumerate() {
        if !rule.config.enabled {
            continue;
        }
        let mut look = Look {
            home,
            is_simple: rule.config.plan.is_none(),
            found: Vec::new(),
            seen: BTreeSet::new(),
        };
        look.rule(rule);
        for what in look.found {
            if let Some(&place) = places.get(&what) {
                missing[place].others += 1;
                continue;
            }
            places.insert(what.clone(), missing.len());
            missing.push(Missing {
                rule: RuleName {
                    number: index + 1,
                    alias: rule.config.alias.as_deref().map(short),
                },
                line: rule.line,
                others: 0,
                what,
            });
        }
    }
    missing
}

/// What a home has.
#[derive(Default)]
struct Known<'h> {
    /// The ids of the entities.
    entities: BTreeSet<String>,
    /// `None` for a home without rooms.
    rooms: Option<Areas<'h>>,
    /// What it can do, by domain and name.
    actions: HashMap<String, HashMap<String, Service>>,
}

impl Known<'_> {
    fn action(&self, domain: &str, service: &str) -> Option<&Service> {
        self.actions.get(domain)?.get(service)
    }
}

/// A look through one rule.
struct Look<'h> {
    /// `None` if nobody knows the home.
    home: Option<&'h Known<'h>>,
    /// Whether the steps are looked at in full. A rule that keeps the answer of an
    /// action (`response_variable`) says more than they do.
    is_simple: bool,
    /// What the home does not have, each thing once, in the order of the rule.
    found: Vec<String>,
    seen: BTreeSet<String>,
}

impl Look<'_> {
    fn miss(&mut self, what: String) {
        if self.seen.insert(what.clone()) {
            self.found.push(what);
        }
    }

    fn rule(&mut self, rule: &Rule) {
        for trigger in &rule.config.triggers {
            self.trigger(trigger);
        }
        self.conditions(&rule.config.conditions);
        self.steps(&rule.config.actions);
    }

    fn trigger(&mut self, trigger: &Trigger) {
        match trigger {
            Trigger::State { entity_id, .. } | Trigger::NumericState { entity_id, .. } => {
                self.entity(entity_id);
            }
            Trigger::Template { value_template } => self.template(value_template),
            Trigger::Event { event_data, .. } => {
                self.entities_in(event_data.as_ref().unwrap_or(&Value::Null));
            }
            Trigger::Lasting { trigger, .. } => self.trigger(trigger),
            Trigger::Time { .. }
            | Trigger::Weekly { .. }
            | Trigger::TimePattern { .. }
            | Trigger::Homeassistant { .. } => {}
        }
    }

    fn conditions(&mut self, conditions: &[Condition]) {
        for condition in conditions {
            self.condition(condition);
        }
    }

    fn condition(&mut self, condition: &Condition) {
        match condition {
            Condition::State { entity_id, .. }
            | Condition::NumericState { entity_id, .. }
            | Condition::Lasting { entity_id, .. } => self.entity(entity_id),
            Condition::Template { value_template } => self.template(value_template),
            Condition::And { conditions }
            | Condition::Or { conditions }
            | Condition::Not { conditions } => self.conditions(conditions),
            Condition::Time { .. } | Condition::Weekday { .. } => {}
        }
    }

    fn steps(&mut self, steps: &[Action]) {
        for step in steps {
            match step {
                Action::Service {
                    domain,
                    service,
                    data,
                } => {
                    if self.action(domain, service, data) {
                        self.kinds(domain, service, data);
                    }
                    self.entities_in(data);
                    self.rooms_in(data);
                }
                Action::WaitForTrigger { trigger, .. } => self.trigger(trigger),
                Action::Repeat { sequence, .. } => self.steps(sequence),
                Action::Choose { choose, default } => {
                    for option in choose {
                        self.conditions(&option.conditions);
                        self.steps(&option.sequence);
                    }
                    self.steps(default);
                }
                Action::If {
                    condition,
                    then,
                    otherwise,
                } => {
                    self.condition(condition);
                    self.steps(then);
                    self.steps(otherwise);
                }
                Action::Scene { .. } | Action::Delay { .. } => {}
            }
        }
    }

    fn entity(&mut self, id: &str) {
        if self.home.is_some_and(|home| !home.entities.contains(id)) {
            self.miss(format!(
                "your home does not know `{}` yet — check the name, `cave-home devices` lists \
                 them; if the device is still to come, the rule works as soon as it is there",
                short(id)
            ));
        }
    }

    fn entities_in(&mut self, data: &Value) {
        for id in ids_in(data) {
            self.entity(id);
        }
    }

    /// The home leaves out whatever is of another kind than `domain`, and the
    /// person looks for the reason at the lamp.
    fn kinds(&mut self, domain: &str, service: &str, data: &Value) {
        if !KINDS.contains(&domain) {
            return;
        }
        let is_for_every_kind = matches!(service, "turn_on" | "turn_off" | "toggle");
        // `script.flash` is a script that somebody has written, and what stands
        // there are its values.
        if domain == "script" && !is_for_every_kind {
            return;
        }
        let mut fields = data.as_object().into_iter().flat_map(|data| data.keys());
        // Something like `brightness` would not be for every kind.
        let is_bare = fields.all(|name| TARGET.contains(&name.as_str()));
        for id in ids_in(data) {
            let kind = id.split_once('.').map_or(id, |(kind, _)| kind);
            if kind == domain || kind == "group" {
                continue;
            }
            let action = short(&format!("{domain}.{service}"));
            let mut what = format!(
                "`{action}` does nothing for `{}`, it is for names that begin with `{domain}.`",
                short(id)
            );
            if is_for_every_kind && is_bare && SWITCHED.contains(&kind) {
                let _ = write!(
                    what,
                    " — write `homeassistant.{service}`, which is for every kind"
                );
            }
            self.miss(what);
        }
    }

    /// The rooms under `area_id` in `data`. The word `none` is no room, and
    /// stands there without a list.
    ///
    /// One that is called by its name is not taken for the room. The rule would
    /// stop to work as soon as somebody gives the room another name, and it
    /// would never have worked in Home Assistant.
    fn rooms_in(&mut self, data: &Value) {
        let Some(home) = self.home else { return };
        let rooms = data.get("area_id").and_then(Value::as_array);
        for room in rooms.into_iter().flatten().filter_map(Value::as_str) {
            if home.rooms.is_some_and(|rooms| rooms.get(room).is_some()) {
                continue;
            }
            let by_name = home.rooms.and_then(|rooms| rooms.by_name(room));
            self.miss(by_name.map_or_else(
                || {
                    format!(
                        "your home does not know the room `{}` yet — check the name; if the room \
                         is still to come, the rule works as soon as it is there",
                        short(room)
                    )
                },
                |known| {
                    format!(
                        "the room `{}` is `{id}` in a rule: write `area_id: {id}`",
                        short(room),
                        id = short(&known.id)
                    )
                },
            ));
        }
    }

    fn template(&mut self, template: &str) {
        for id in asked_for(template) {
            self.entity(&id);
        }
    }

    /// Whether there is such an action, as far as anybody knows.
    fn action(&mut self, domain: &str, service: &str, data: &Value) -> bool {
        let Some(home) = self.home else { return true };
        let name = short(&format!("{domain}.{service}"));
        let Some(action) = home.action(domain, service) else {
            self.miss(format!(
                "your home has no action `{name}` yet, and the rule stops at that step"
            ));
            return false;
        };
        if action.supports_response == SupportsResponse::Only {
            if self.is_simple {
                self.miss(format!(
                    "`{name}` only gives an answer, and the rule stops at that step unless a \
                     `response_variable` keeps it"
                ));
            }
        } else if self.is_taken(action, data) && domain == GENERAL {
            self.passed_on(home, service, data);
        }
        true
    }

    /// Whether `action` takes the `data`. The home checks them as it does in a
    /// call of it, and there is no call.
    fn is_taken(&mut self, action: &Service, data: &Value) -> bool {
        let checked = action.schema.as_ref().map(|check| check(data));
        let Some(Err(error)) = checked else {
            return true;
        };
        let why = match error {
            HassError::ServiceValidationError(why) => why,
            other => other.to_string(),
        };
        self.miss(format!(
            "{}, and the rule stops at that step",
            one_line(&why, 200)
        ));
        false
    }

    /// What the kinds of the entities in `data` say to a general action. The
    /// ones in a room do not have to take all of it.
    fn passed_on(&mut self, home: &Known<'_>, service: &str, data: &Value) {
        if !TARGET.iter().any(|name| data.get(name).is_some()) {
            self.miss(format!(
                "`{GENERAL}.{service}` does nothing without an `entity_id` or an `area_id`: whom \
                 it is for"
            ));
        }
        // Of the rooms and devices a kind is told only if it has something there, and a
        // rule, which does not take them, never has.
        let mut told = data.clone();
        if let Some(told) = told.as_object_mut() {
            told.retain(|name, _| name == "entity_id" || !TARGET.contains(&name.as_str()));
        }
        let mut asked = BTreeSet::new();
        for id in ids_in(data) {
            let kind = id.split_once('.').map_or(id, |(kind, _)| kind);
            // It is for everything in there, of whatever kind.
            if kind == "group" {
                continue;
            }
            if let Some(action) = home.action(kind, service) {
                if asked.insert(kind) {
                    self.is_taken(action, &told);
                }
            } else if home.entities.contains(id) {
                self.miss(format!(
                    "`{GENERAL}.{service}` does nothing for `{}`: there is no `{kind}.{service}`",
                    short(id)
                ));
            }
        }
    }
}

/// The ids under `entity_id` in the `data` of an action: one or a list. The
/// words `all` and `none` are no ids.
fn ids_in(data: &Value) -> impl Iterator<Item = &str> {
    let ids = match data.get("entity_id") {
        Some(Value::Array(ids)) => ids.as_slice(),
        Some(id) => std::slice::from_ref(id),
        None => &[],
    };
    let ids = ids.iter().filter_map(Value::as_str);
    ids.filter(|id| valid_entity_id(id))
}

/// The functions of a template that ask for an entity, by its id first.
const FUNCTIONS: [&str; 3] = ["states", "is_state", "state_attr"];

/// The ids of the entities `template` asks for. One that the template puts
/// together itself cannot be told.
fn asked_for(template: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for (bracket, _) in template.match_indices('(') {
        let function = template[..bracket].trim_end();
        if !FUNCTIONS.iter().any(|name| function.ends_with(name)) {
            continue;
        }
        let argument = template[bracket + 1..].trim_start();
        let quoted = ['"', '\'']
            .into_iter()
            .find_map(|quote| argument.strip_prefix(quote)?.split_once(quote));
        // As the engine reads it, in capital letters as well.
        let id = quoted.map(|(id, _)| id.to_ascii_lowercase());
        ids.extend(id.filter(|id| valid_entity_id(id)));
    }
    ids
}

/// A name for a message, as the reader of the file cuts it.
fn short(name: &str) -> String {
    one_line(name, 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_automation::rules::from_text;

    /// A rule with an entity in every place that can have one, called by the
    /// place, in the order of the text.
    const EVERYWHERE: &str = r#"
- triggers:
    - { trigger: state, entity_id: my.trigger }
    - { trigger: numeric_state, entity_id: my.number, above: 1 }
    - { trigger: template, value_template: "{{ is_state('my.template', 'on') }}" }
    - { trigger: event, event_type: bell, event_data: { entity_id: my.event } }
  conditions:
    - { condition: state, entity_id: my.state, state: "on" }
    - { condition: numeric_state, entity_id: my.level, above: 1 }
    - or:
        - "{{ states('my.either') == 'on' }}"
        - not: { condition: state, entity_id: my.neither, state: "on" }
        - and: { condition: state, entity_id: my.both, state: "on" }
  actions:
    - { action: light.turn_on, target: { entity_id: [my.first, my.second] } }
    - if: { condition: state, entity_id: my.if, state: "on" }
      then: { action: light.turn_on, target: { entity_id: my.then } }
      else: { action: light.turn_on, target: { entity_id: my.else } }
    - choose:
        - conditions: { condition: state, entity_id: my.option, state: "on" }
          sequence: { action: light.turn_on, target: { entity_id: my.chosen } }
      default: { action: light.turn_on, target: { entity_id: my.default } }
    - repeat:
        count: 2
        sequence: { action: light.turn_on, target: { entity_id: my.repeated } }
    - wait_for_trigger: { trigger: state, entity_id: my.wait, to: "on" }
    - { condition: state, entity_id: my.gate, state: "on" }
    - { action: light.turn_on, target: { entity_id: my.last } }
    - { action: light.turn_on, target: { entity_id: my.last } }
"#;

    #[test]
    fn every_part_of_a_rule_is_looked_at() -> Result<(), String> {
        let file = from_text(EVERYWHERE).map_err(|problems| format!("{problems:#?}"))?;
        let home = Known::default();
        let mut look = Look {
            home: Some(&home),
            is_simple: true,
            found: Vec::new(),
            seen: BTreeSet::new(),
        };
        look.rule(file.rules.first().ok_or("no rule")?);
        // What stands behind each `my.`, up to the end of the word.
        let places = |text: &str| -> Vec<String> {
            let words = text.split("my.").skip(1);
            let words = words.map(|word| word.split(|c: char| !c.is_alphanumeric()));
            let mut places: Vec<String> = words
                .filter_map(|mut parts| parts.next().map(str::to_owned))
                .collect();
            // The last one stands there twice.
            places.dedup();
            places
        };
        assert_eq!(places(&look.found.concat()), places(EVERYWHERE));
        // The action itself is one more thing this home does not have.
        let actions = look.found.iter().filter(|what| what.contains("action"));
        assert_eq!(actions.count(), 1);
        Ok(())
    }

    #[test]
    fn a_template_names_the_entities_it_asks_for() {
        let cases: [(&str, &[&str]); 9] = [
            ("{{ is_state('light.stairs', 'on') }}", &["light.stairs"]),
            (
                "{{ states(\"sensor.bath\") | float(0) > states( 'sensor.hall' ) | float(0) }}",
                &["sensor.bath", "sensor.hall"],
            ),
            (
                "{{ state_attr('light.stairs', 'brightness') }}",
                &["light.stairs"],
            ),
            (
                "{{ is_state ('Light.Stairs', states('input_text.want')) }}",
                &["light.stairs", "input_text.want"],
            ),
            // Not an id, but what an entity may say, or a part of one.
            (
                "{{ states('sensor.bath') == 'light.on' }}",
                &["sensor.bath"],
            ),
            ("{{ states('sensor.' ~ 'bath') }}", &[]),
            ("{{ states() | length }}", &[]),
            ("{{ states('sensor.bath }}", &[]),
            ("{{ 'the state of light.stairs' }}", &[]),
        ];
        for (template, expected) in cases {
            assert_eq!(asked_for(template), expected, "{template}");
        }
    }
}
