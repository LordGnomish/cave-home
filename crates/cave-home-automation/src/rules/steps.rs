// SPDX-License-Identifier: Apache-2.0
//! The steps of a rule: actions, waits, and blocks with steps in them.

use serde_json::{Map, Value as Json, json};

use crate::automation::plan::{Choice, Length, Named, Plan, Rounds, Step, StepKind};
use crate::state::valid_entity_id;

use super::conditions::is_condition;
use super::findings::Read;
use super::nearest::nearest;
use super::problem::{Expected, NotYet, Part, ProblemKind};
use super::reader::{Asked, Given, Reader, Shape, Spot, only_once};
use super::values::{Scalar, is_hours_or_minutes, is_template, milliseconds, scalar, seconds};
use super::yaml::{Field, Node, Value};
use super::{MAX_DEPTH, cut};

/// The fields that say what a step is, in the order in which Home Assistant
/// looks for them (`ACTIONS_MAP` in `helpers/config_validation.py`). A condition is a step as well.
const KINDS: &[&str] = &[
    "delay",
    "wait_template",
    "event",
    "device_id",
    "scene",
    "repeat",
    "choose",
    "wait_for_trigger",
    "variables",
    "if",
    "action",
    "service",
    "service_template",
    "stop",
    "parallel",
    "sequence",
    "set_conversation_response",
];

/// The kinds worth to be suggested for a step that has none.
const SUGGESTED: &[&str] = &[
    "action",
    "service",
    "delay",
    "choose",
    "if",
    "repeat",
    "sequence",
    "condition",
    "wait_for_trigger",
    "wait_template",
    "parallel",
    "variables",
    "scene",
    "event",
];

/// What an action can be aimed at.
const TARGETS: [&str; 3] = ["entity_id", "area_id", "device_id"];

/// What it cannot be aimed at yet.
const OTHER_TARGETS: [&str; 3] = ["floor_id", "label_id", "exclude"];

const CALL: Shape = Shape {
    part: Part::Step(Some("action")),
    fields: &[
        "action",
        "target",
        "data",
        "entity_id",
        "response_variable",
        "enabled",
        "continue_on_error",
    ],
    older: &[
        ("service", "action"),
        ("service_template", "action"),
        ("data_template", "data"),
    ],
    no_effect: &["alias", "note", "metadata"],
    not_yet: &[],
};

const TARGET: Shape = Shape {
    part: Part::Target,
    fields: &TARGETS,
    older: &[],
    no_effect: &[],
    not_yet: &[
        ("floor_id", NotYet::Target("floor_id")),
        ("label_id", NotYet::Target("label_id")),
        ("exclude", NotYet::Target("exclude")),
    ],
};

const DELAY: Shape = Shape {
    part: Part::Step(Some("delay")),
    fields: &["delay", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias", "note"],
    not_yet: &[],
};

const VARIABLES: Shape = Shape {
    part: Part::Step(Some("variables")),
    fields: &["variables", "enabled", "continue_on_error"],
    ..DELAY
};

const SCENE: Shape = Shape {
    part: Part::Step(Some("scene")),
    fields: &["scene", "enabled", "continue_on_error"],
    no_effect: &["alias", "note", "metadata"],
    ..DELAY
};

const EVENT: Shape = Shape {
    part: Part::Step(Some("event")),
    fields: &["event", "event_data", "enabled", "continue_on_error"],
    older: &[("event_data_template", "event_data")],
    ..DELAY
};

const STOP: Shape = Shape {
    part: Part::Step(Some("stop")),
    fields: &["stop", "error", "enabled", "continue_on_error"],
    // The answer of a script; nobody asks a rule for one.
    no_effect: &["alias", "note", "response_variable"],
    ..DELAY
};

const PARALLEL: Shape = Shape {
    part: Part::Step(Some("parallel")),
    fields: &["parallel", "enabled", "continue_on_error"],
    ..DELAY
};

const WAIT_TEMPLATE: Shape = Shape {
    part: Part::Step(Some("wait_template")),
    fields: &[
        "wait_template",
        "timeout",
        "continue_on_timeout",
        "enabled",
        "continue_on_error",
    ],
    ..DELAY
};

const DURATION: Shape = Shape {
    part: Part::Duration,
    fields: &["days", "hours", "minutes", "seconds", "milliseconds"],
    older: &[],
    no_effect: &[],
    not_yet: &[],
};

const CHOOSE: Shape = Shape {
    part: Part::Step(Some("choose")),
    fields: &["choose", "default", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias", "note"],
    not_yet: &[],
};

const CHOICE: Shape = Shape {
    part: Part::Choice,
    fields: &["conditions", "sequence"],
    older: &[],
    no_effect: &["alias", "note"],
    not_yet: &[],
};

const IF: Shape = Shape {
    part: Part::Step(Some("if")),
    fields: &["if", "then", "else", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias", "note"],
    not_yet: &[],
};

const REPEAT_STEP: Shape = Shape {
    part: Part::Step(Some("repeat")),
    fields: &["repeat", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias", "note"],
    not_yet: &[],
};

const REPEAT: Shape = Shape {
    part: Part::Step(Some("repeat")),
    fields: &["count", "while", "until", "for_each", "sequence"],
    older: &[],
    no_effect: &[],
    not_yet: &[],
};

const WAIT: Shape = Shape {
    part: Part::Step(Some("wait_for_trigger")),
    fields: &[
        "wait_for_trigger",
        "timeout",
        "continue_on_timeout",
        "enabled",
        "continue_on_error",
    ],
    older: &[],
    no_effect: &["alias", "note"],
    not_yet: &[],
};

const SEQUENCE: Shape = Shape {
    part: Part::Step(Some("sequence")),
    fields: &["sequence", "enabled", "continue_on_error"],
    older: &[],
    no_effect: &["alias", "note", "metadata"],
    not_yet: &[],
};

/// How a step stands in the rule: turned on by a template, and left behind
/// when it fails.
type Manner = (Option<String>, bool);

impl Reader<'_> {
    /// The steps in `spot`, of which there has to be one.
    pub(super) fn some_steps(&mut self, spot: Spot<'_>, depth: usize) -> Vec<Step> {
        let items = self.some_items(spot);
        self.sequence(items, depth)
    }

    /// The steps in `spot`: an empty list is a block that does nothing, but a
    /// field without a value is one that is not finished.
    fn steps(&mut self, spot: Spot<'_>, depth: usize) -> Vec<Step> {
        if matches!(spot.node.value, Value::Nothing) {
            self.empty(spot);
        }
        self.sequence(Self::items(spot), depth)
    }

    /// Steps one after the other. Those that are turned off are left out.
    fn sequence(&mut self, items: &[Node], depth: usize) -> Vec<Step> {
        let mut steps = Vec::new();
        for item in items {
            if self.found.is_full() {
                break;
            }
            if depth > MAX_DEPTH {
                self.tell(item.at, ProblemKind::TooDeep);
                break;
            }
            // The problem is told, and the next step is read.
            steps.extend(self.step_in(item, depth).ok().flatten());
        }
        steps
    }

    /// One step, `None` if it is turned off.
    fn step_in(&mut self, node: &Node, depth: usize) -> Read<Option<Step>> {
        if is_condition(node) {
            let goes_on = node.field("continue_on_error").map(Spot::from);
            if let Some(spot) = goes_on {
                self.yes_or_no(spot)?;
            }
            if !self.counts(node) {
                return Ok(None);
            }
            let enabled = node.field("enabled").map(Spot::from);
            let enabled = enabled.map(|spot| self.enabled_in(spot, Asked::InRun));
            let check = self.block(node)?;
            return Ok(Some(Step {
                enabled: enabled.transpose()?.flatten(),
                ..StepKind::Check(check).into()
            }));
        }
        if !self.is_part(node, Part::Step(None)) {
            return Err(super::findings::Findings::told_before());
        }
        if self.is_off(node) {
            return Ok(None);
        }
        let kind = KINDS.iter().find_map(|kind| {
            let field = node.field(kind)?;
            Some((*kind, field))
        });
        let Some((kind, field)) = kind else {
            return Err(self.no_kind(node, Part::Step(None), "action", SUGGESTED));
        };
        let (kind, manner) = self.step(node, (kind, field), depth)?;
        let (enabled, goes_on) = manner?;
        Ok(Some(Step {
            kind,
            enabled,
            goes_on,
        }))
    }

    fn step(
        &mut self,
        node: &Node,
        (kind, field): (&'static str, &Field),
        depth: usize,
    ) -> Read<(StepKind, Read<Manner>)> {
        let spot = Spot::from(field);
        let shape = match kind {
            "action" | "service" | "service_template" => &CALL,
            "delay" => &DELAY,
            "choose" => &CHOOSE,
            "if" => &IF,
            "repeat" => &REPEAT_STEP,
            "wait_for_trigger" => &WAIT,
            "wait_template" => &WAIT_TEMPLATE,
            "sequence" => &SEQUENCE,
            "variables" => &VARIABLES,
            "scene" => &SCENE,
            "event" => &EVENT,
            "stop" => &STOP,
            "parallel" => &PARALLEL,
            kind => return Err(self.tell(field.at, ProblemKind::NotYet(NotYet::Step(kind)))),
        };
        let given = self.given(node, shape);
        let goes_on = given.get("continue_on_error");
        let goes_on = goes_on.map_or(Ok(false), |field| self.yes_or_no(field.into()));
        // Unlike a trigger, a step knows the states and the variables by then.
        let enabled = self.enabled(&given, Asked::InRun);
        let manner = enabled.and_then(|enabled| Ok((enabled, goes_on?)));
        let step = match kind {
            "delay" => StepKind::Delay(self.duration(spot)?),
            "choose" => {
                let options = self.choices(spot, depth);
                let default = self.other_steps(&given, "default", depth);
                StepKind::Choose { options, default }
            }
            "if" => {
                let conditions = self.some_conditions(spot);
                let then = self.need(&given, "then");
                let then = then.map(|field| self.steps(field.into(), depth + 1));
                let otherwise = self.other_steps(&given, "else", depth);
                StepKind::If {
                    conditions,
                    then: then?,
                    otherwise,
                }
            }
            "repeat" => self.repeat(spot, depth)?,
            "wait_for_trigger" => self.wait(&given, spot)?,
            "wait_template" => {
                let template = self.template(spot, "wait_template", Asked::InRun);
                let (timeout, goes_on) = self.timeout(&given)?;
                StepKind::WaitTemplate {
                    template: template?,
                    timeout,
                    goes_on,
                }
            }
            "sequence" => StepKind::Sequence(self.steps(spot, depth + 1)),
            "variables" => StepKind::Variables(self.names(spot, Asked::InRun)?),
            "scene" => self.scene(spot)?,
            "event" => {
                let data = given.get("event_data").map(Spot::from);
                let data = data.map(|spot| match &spot.node.value {
                    Value::Fields(_) | Value::Nothing => self.json(spot, Asked::InRun),
                    _ => Err(self.wrong(spot, Expected::Fields)),
                });
                let event_type = self.word(spot)?.to_owned();
                if event_type.is_empty() {
                    return Err(self.empty(spot));
                }
                let data = data.transpose()?.unwrap_or_default();
                StepKind::Event { event_type, data }
            }
            "stop" => {
                let is_error = given.get("error");
                let is_error = is_error.map_or(Ok(false), |field| self.yes_or_no(field.into()));
                if let Some(answer) = node.field("response_variable") {
                    if matches!(is_error, Ok(true)) {
                        let (first, second) = ("error", "response_variable");
                        return Err(self.tell(answer.at, ProblemKind::Both { first, second }));
                    }
                }
                let reason = match &spot.node.value {
                    Value::Nothing => String::new(),
                    _ => self.text(spot)?.to_owned(),
                };
                StepKind::Stop {
                    reason,
                    is_error: is_error?,
                }
            }
            "parallel" => StepKind::Parallel(self.branches(spot, depth)),
            _ => self.call(&given)?,
        };
        Ok((step, manner))
    }

    /// The steps in a field that need not be there.
    fn other_steps(&mut self, given: &Given<'_>, name: &str, depth: usize) -> Vec<Step> {
        let spot = given.get(name).map(Spot::from);
        spot.map_or_else(Vec::new, |spot| self.sequence(Self::items(spot), depth + 1))
    }

    /// What is done side by side: steps, or sequences of steps.
    fn branches(&mut self, spot: Spot<'_>, depth: usize) -> Vec<Vec<Step>> {
        let mut branches = Vec::new();
        for item in self.some_items(spot) {
            if self.found.is_full() {
                break;
            }
            branches.push(self.sequence(std::slice::from_ref(item), depth + 1));
        }
        branches
    }

    /// A scene is turned on by its action, for every kind of home the same.
    fn scene(&mut self, spot: Spot<'_>) -> Read<StepKind> {
        let id = self.word(spot)?.to_ascii_lowercase();
        if !id.starts_with("scene.") || !valid_entity_id(&id) {
            let text = cut(&id);
            return Err(self.tell(spot.at, ProblemKind::EntityId { text }));
        }
        Ok(StepKind::Call {
            action: "scene.turn_on".to_owned(),
            target: Json::Null,
            data: json!({ "entity_id": [id] }),
            response_variable: None,
        })
    }

    fn call(&mut self, given: &Given<'_>) -> Read<StepKind> {
        let action = self
            .need(given, "action")
            .and_then(|field| self.action_name(field.into()));
        let mut data = Map::new();
        let mut aims: Vec<Spot<'_>> = given.get("entity_id").map(Spot::from).into_iter().collect();
        let mut target = Json::Null;
        if let Some(spot) = given.get("target").map(Spot::from) {
            match self.whole_template(spot) {
                Some(template) => target = template?,
                None => aims.extend(self.target(spot)),
            }
        }
        let mut all_data = None;
        if let Some(spot) = given.get("data").map(Spot::from) {
            match self.whole_template(spot) {
                Some(template) => all_data = Some(template?),
                None => aims.extend(self.data(spot, &mut data)),
            }
        }
        aims.sort_by_key(|aim| aim.at);
        for (index, aim) in aims.iter().enumerate() {
            let first = aims[..index].iter().find(|first| first.name == aim.name);
            if let Some(first) = first {
                let twice = ProblemKind::FieldTwice {
                    field: cut(aim.name),
                    first_line: first.at.line,
                };
                self.tell(aim.at, twice);
            } else if let Ok(aimed_at) = self.aim(*aim) {
                data.insert(aim.name.to_owned(), aimed_at);
            }
        }
        let response_variable = given.get("response_variable");
        let response_variable = response_variable.map(|field| self.word(field.into()));
        let mut data = Json::Object(data);
        if let Some(template) = all_data {
            // What stands next to it is said like a target.
            if data.as_object().is_some_and(|data| !data.is_empty()) {
                target = data;
            }
            data = template;
        } else if holds_template(&data["entity_id"]) {
            // The ids that come out of it are looked at like those of a target.
            let ids = data
                .as_object_mut()
                .and_then(|data| data.remove("entity_id"));
            target = json!({ "entity_id": ids });
        }
        Ok(StepKind::Call {
            action: action?,
            target,
            data,
            response_variable: response_variable.transpose()?.map(str::to_owned),
        })
    }

    /// `spot` if it is one template for a whole block.
    fn whole_template(&mut self, spot: Spot<'_>) -> Option<Read<Json>> {
        match &spot.node.value {
            Value::Text { text, .. } if is_template(text) => {
                Some(self.template(spot, "data", Asked::InRun).map(Json::from))
            }
            _ => None,
        }
    }

    /// `light.turn_on`, or a template that gives such a name.
    fn action_name(&mut self, spot: Spot<'_>) -> Read<String> {
        if let Value::Text { text, .. } = &spot.node.value {
            if is_template(text) {
                return self.template(spot, "action", Asked::InRun);
            }
        }
        let name = self.word(spot)?.to_ascii_lowercase();
        if valid_entity_id(&name) {
            return Ok(name);
        }
        let text = cut(&name);
        Err(self.tell(spot.at, ProblemKind::ActionName { text }))
    }

    /// The [`TARGETS`] in a target.
    fn target<'n>(&mut self, spot: Spot<'n>) -> Vec<Spot<'n>> {
        match &spot.node.value {
            Value::Nothing => Vec::new(),
            Value::Fields(_) => {
                let given = self.given(spot.node, &TARGET);
                let aims = TARGETS.iter().filter_map(|name| given.get(name));
                aims.map(Spot::from).collect()
            }
            _ => {
                self.wrong(spot, Expected::Fields);
                Vec::new()
            }
        }
    }

    /// The data of an action, without the [`TARGETS`] in it, which was the
    /// way to aim before there was `target`, and which are returned.
    fn data<'n>(&mut self, spot: Spot<'n>, data: &mut Map<String, Json>) -> Vec<Spot<'n>> {
        let mut aims = Vec::new();
        let fields = match &spot.node.value {
            Value::Fields(fields) => fields,
            Value::Nothing => return aims,
            _ => {
                self.wrong(spot, Expected::Fields);
                return aims;
            }
        };
        for field in fields {
            let other = OTHER_TARGETS.iter().find(|name| **name == field.name);
            if let Some(other) = other {
                self.tell(field.at, ProblemKind::NotYet(NotYet::Target(other)));
            } else if TARGETS.contains(&field.name.as_str()) {
                aims.push(field.into());
            } else if let (Ok(name), Ok(value)) = (
                self.field_name(field, Asked::InRun),
                self.json(field.into(), Asked::InRun),
            ) {
                data.insert(name, value);
            }
        }
        aims
    }

    /// The entities, the rooms or the devices of an action in the form Home
    /// Assistant hands to it: a list of ids, the word `none`, for entities also
    /// the word `all`, or templates that give such.
    fn aim(&mut self, spot: Spot<'_>) -> Read<Json> {
        if let Value::Text { text, .. } = &spot.node.value {
            let word = text.trim().to_ascii_lowercase();
            if word == "none" || (word == "all" && spot.name == "entity_id") {
                return Ok(Json::String(word));
            }
        }
        if spot.name == "entity_id" {
            if has_template(spot.node) {
                return self.json(spot, Asked::InRun);
            }
            return self.entity_ids(spot).map(Json::from);
        }
        let ids = self.one_or_more(spot, |reader, spot| match &spot.node.value {
            Value::Text { text, .. } if is_template(text) => {
                reader.template(spot, "target", Asked::InRun)
            }
            // A device has another id after every start of the home.
            _ if spot.name == "device_id" => {
                let device = ProblemKind::NotYet(NotYet::Target("device_id"));
                Err(reader.tell(spot.at, device))
            }
            _ => reader.word(spot).map(str::to_owned),
        })?;
        Ok(match (&spot.node.value, ids.as_slice()) {
            // A template may give a list.
            (Value::Text { .. }, [only]) if is_template(only) => json!(only),
            _ => only_once(ids).into(),
        })
    }

    /// The name of `field`, which can be a template.
    fn field_name(&mut self, field: &Field, asked: Asked) -> Read<String> {
        if is_template(&field.name) {
            self.checked(field.at, &field.name, asked)?;
        }
        Ok(field.name.clone())
    }

    /// Names with values that a rule sets, in their order.
    pub(super) fn names(&mut self, spot: Spot<'_>, asked: Asked) -> Read<Named> {
        let fields = match &spot.node.value {
            Value::Fields(fields) => fields,
            Value::Nothing => return Ok(Vec::new()),
            _ => return Err(self.wrong(spot, Expected::Fields)),
        };
        let named: Vec<Read<(String, Json)>> = fields
            .iter()
            .map(|field| Ok((field.name.clone(), self.json(field.into(), asked)?)))
            .collect();
        named.into_iter().collect()
    }

    /// The same for the field `name` of a part, if it has one.
    pub(super) fn named(&mut self, given: &Given<'_>, name: &str, asked: Asked) -> Read<Named> {
        let field = given.get(name);
        field.map_or_else(|| Ok(Vec::new()), |field| self.names(field.into(), asked))
    }

    /// A value for an action or from an event, of the kind it is written as.
    /// Every text in it can be a template that is `asked` then. What a `duration`
    /// without quotes means nobody can tell from that alone.
    pub(super) fn json(&mut self, spot: Spot<'_>, asked: Asked) -> Read<Json> {
        match &spot.node.value {
            Value::Nothing => Ok(Json::Null),
            Value::Text { text, .. } if is_template(text) => {
                if asked == Asked::Never {
                    return Err(self.wrong(spot, Expected::Text));
                }
                self.checked(spot.at, text, asked)?;
                Ok(Json::String(text.clone()))
            }
            Value::Text { text, plain: true }
                if spot.name == "duration" && is_hours_or_minutes(text) =>
            {
                let text = cut(text);
                Err(self.tell(spot.at, ProblemKind::HoursOrMinutes { text }))
            }
            Value::Text { text, plain } => match scalar(text) {
                _ if !plain => Ok(Json::String(text.clone())),
                Scalar::Text => Ok(Json::String(text.clone())),
                Scalar::Bool(value) => Ok(Json::Bool(value)),
                Scalar::Number(number) => Ok(Json::Number(number)),
                Scalar::Word(yes) => {
                    let text = text.clone();
                    Err(self.tell(spot.at, ProblemKind::WordOrYesNo { text, yes }))
                }
                Scalar::Unsure => {
                    let text = cut(text);
                    Err(self.tell(spot.at, ProblemKind::NumberOrText { text }))
                }
            },
            Value::List(items) => {
                let values: Vec<Read<Json>> = items
                    .iter()
                    .map(|item| self.json(spot.item(item), asked))
                    .collect();
                values
                    .into_iter()
                    .collect::<Read<Vec<Json>>>()
                    .map(Json::Array)
            }
            Value::Fields(fields) => {
                let values: Vec<Read<(String, Json)>> = fields
                    .iter()
                    .map(|field| {
                        let name = self.field_name(field, asked);
                        let value = self.json(field.into(), asked);
                        Ok((name?, value?))
                    })
                    .collect();
                values
                    .into_iter()
                    .collect::<Read<Map<String, Json>>>()
                    .map(Json::Object)
            }
            Value::Unusable => Err(self.wrong(spot, Expected::Text)),
        }
    }

    /// A duration in one of its forms
    /// (<https://www.home-assistant.io/docs/automation/durations/>), or a
    /// template for one or for its parts.
    pub(super) fn duration(&mut self, spot: Spot<'_>) -> Read<Length> {
        let seconds = match &spot.node.value {
            Value::Text { text, .. } if is_template(text) => {
                self.checked(spot.at, text, Asked::InRun)?;
                return Ok(Length::Asked(Json::String(text.clone())));
            }
            Value::Text { text, plain } => {
                if *plain && is_hours_or_minutes(text) {
                    let text = cut(text);
                    return Err(self.tell(spot.at, ProblemKind::HoursOrMinutes { text }));
                }
                self.has_one_meaning(spot, text, *plain)?;
                seconds(text)
            }
            Value::Fields(fields) if !fields.is_empty() => {
                if has_template(spot.node) {
                    self.given(spot.node, &DURATION);
                    return self.json(spot, Asked::InRun).map(Length::Asked);
                }
                Some(self.seconds(spot, Expected::Duration)?)
            }
            _ => None,
        };
        let seconds = seconds.ok_or_else(|| self.wrong(spot, Expected::Duration))?;
        let length = milliseconds(seconds);
        let length = length.ok_or_else(|| self.tell(spot.at, ProblemKind::WaitTooLong))?;
        Ok(Length::Milliseconds(length))
    }

    /// The seconds of a duration that is a block of fields. Only an
    /// [`Expected::Offset`] can have a minus.
    pub(super) fn seconds(&mut self, spot: Spot<'_>, expected: Expected) -> Read<f64> {
        let given = self.given(spot.node, &DURATION);
        let mut seconds = 0.0;
        let mut told = None;
        for (name, length) in [
            ("days", 86_400.0),
            ("hours", 3_600.0),
            ("minutes", 60.0),
            ("seconds", 1.0),
            ("milliseconds", 0.001),
        ] {
            let Some(spot) = given.get(name).map(Spot::from) else {
                continue;
            };
            match self.number(spot) {
                Ok(count) if count >= 0.0 || expected == Expected::Offset => {
                    seconds = count.mul_add(length, seconds);
                }
                Ok(_) => told = Some(self.wrong(spot, expected)),
                Err(before) => told = Some(before),
            }
        }
        told.map_or(Ok(seconds), Err)
    }

    fn choices(&mut self, spot: Spot<'_>, depth: usize) -> Vec<Choice> {
        let mut choices = Vec::new();
        for item in self.some_items(spot) {
            if !self.is_part(item, Part::Choice) {
                continue;
            }
            let given = self.given(item, &CHOICE);
            let conditions = self.need(&given, "conditions").map(|field| {
                // `[]` is a choice that always fits; nothing at all is one
                // that is not finished.
                if matches!(field.value.value, Value::Nothing) {
                    self.empty(field.into());
                }
                self.conditions(field.into())
            });
            let steps = self.need(&given, "sequence");
            let steps = steps.map(|field| self.steps(field.into(), depth + 1));
            if let (Ok(conditions), Ok(steps)) = (conditions, steps) {
                choices.push(Choice { conditions, steps });
            }
        }
        choices
    }

    fn repeat(&mut self, spot: Spot<'_>, depth: usize) -> Read<StepKind> {
        const WAYS: [&str; 4] = ["count", "while", "until", "for_each"];
        if !matches!(spot.node.value, Value::Fields(_)) {
            return Err(self.wrong(spot, Expected::Fields));
        }
        let given = self.given(spot.node, &REPEAT);
        let mut ways = WAYS.iter().filter_map(|way| Some((*way, given.get(way)?)));
        let (first, second) = (ways.next(), ways.next());
        let rounds = match (first, second) {
            (Some((first, a)), Some((second, b))) => {
                Err(self.tell(a.at.max(b.at), ProblemKind::Both { first, second }))
            }
            (Some(("while", field)), None) => Ok(Rounds::While(self.some_conditions(field.into()))),
            (Some(("until", field)), None) => Ok(Rounds::Until(self.some_conditions(field.into()))),
            (Some(("for_each", field)), None) => self.each(field.into()).map(Rounds::ForEach),
            (Some((_, field)), None) => self.count(field.into()).map(Rounds::Count),
            (None, _) => Err(self
                .need(&given, "count")
                .err()
                .unwrap_or_else(super::findings::Findings::told_before)),
        };
        let steps = self.need(&given, "sequence");
        let steps = steps.map(|field| self.steps(field.into(), depth + 1));
        Ok(StepKind::Repeat {
            rounds: rounds?,
            steps: steps?,
        })
    }

    /// The list that is gone through, or a template that gives one.
    fn each(&mut self, spot: Spot<'_>) -> Read<Json> {
        match &spot.node.value {
            Value::Text { text, .. } if is_template(text) => self.json(spot, Asked::InRun),
            Value::List(items) if !items.is_empty() => self.json(spot, Asked::InRun),
            Value::List(_) => Err(self.empty(spot)),
            _ => Err(self.wrong(spot, Expected::List)),
        }
    }

    fn count(&mut self, spot: Spot<'_>) -> Read<Json> {
        if let Value::Text { text, plain } = &spot.node.value {
            if is_template(text) {
                return self.json(spot, Asked::InRun);
            }
            self.has_one_meaning(spot, text, *plain)?;
            if let Ok(count) = text.trim().parse::<u32>() {
                return Ok(json!(count));
            }
        }
        Err(self.wrong(spot, Expected::WholeNumber))
    }

    /// A wait for one trigger or for the first of several.
    fn wait(&mut self, given: &Given<'_>, spot: Spot<'_>) -> Read<StepKind> {
        self.is_in_run = true;
        let triggers = self.triggers(spot);
        self.is_in_run = false;
        let (timeout, goes_on) = self.timeout(given)?;
        Ok(StepKind::WaitForTrigger {
            triggers,
            timeout,
            goes_on,
        })
    }

    /// How long a step waits, and whether the rule goes on then.
    fn timeout(&mut self, given: &Given<'_>) -> Read<(Option<Length>, bool)> {
        let timeout = given.get("timeout").map(Spot::from);
        let goes_on = given.get("continue_on_timeout").map(Spot::from);
        let is_on = goes_on.map_or(Ok(true), |spot| self.yes_or_no(spot));
        let Some(timeout) = timeout else {
            if let Some(goes_on) = goes_on {
                self.found
                    .note(given.part, "continue_on_timeout", goes_on.at.line);
            }
            return is_on.map(|_| (None, true));
        };
        let timeout = self.duration(timeout)?;
        Ok((Some(timeout), is_on?))
    }

    /// How a rule runs beside itself.
    pub(super) fn beside(&mut self, given: &Given<'_>, plan: &mut Plan) {
        use crate::automation::plan::{Exceeded, Mode};
        const LEVELS: [&str; 7] = [
            "silent", "debug", "info", "warning", "error", "critical", "fatal",
        ];
        if let Some(field) = given.get("mode") {
            plan.mode = match self.mode(field.into()) {
                Ok("restart") => Mode::Restart,
                Ok("queued") => Mode::Queued,
                Ok("parallel") => Mode::Parallel,
                _ => Mode::Single,
            };
        }
        let has_more = matches!(plan.mode, Mode::Queued | Mode::Parallel);
        if let Some(spot) = given.get("max").map(Spot::from) {
            let max = match &spot.node.value {
                Value::Text { text, .. } => text.trim().parse::<usize>().ok(),
                _ => None,
            };
            match max.filter(|max| *max >= 2) {
                Some(max) if has_more => plan.max = Some(max),
                None if has_more => {
                    self.wrong(spot, Expected::Runs);
                }
                Some(_) | None => self.found.note(given.part, "max", spot.at.line),
            }
        }
        if let Some(spot) = given.get("max_exceeded").map(Spot::from) {
            let Ok(word) = self.word(spot) else { return };
            plan.max_exceeded = match word.to_ascii_lowercase().as_str() {
                "silent" => Exceeded::Silent,
                "debug" => Exceeded::Debug,
                "info" => Exceeded::Info,
                "warning" | "warn" => Exceeded::Warning,
                "error" | "critical" | "fatal" => Exceeded::Error,
                word => {
                    let problem = ProblemKind::WrongWord {
                        field: "max_exceeded",
                        word: cut(word),
                        words: &LEVELS,
                        nearest: nearest(word, LEVELS),
                    };
                    self.tell(spot.at, problem);
                    return;
                }
            };
        }
    }
}

/// Whether there is a template somewhere in `node`.
fn has_template(node: &Node) -> bool {
    match &node.value {
        Value::Text { text, .. } => is_template(text),
        Value::List(items) => items.iter().any(has_template),
        Value::Fields(fields) => fields.iter().any(|field| has_template(&field.value)),
        _ => false,
    }
}

fn holds_template(value: &Json) -> bool {
    match value {
        Json::String(text) => is_template(text),
        Json::Array(items) => items.iter().any(holds_template),
        _ => false,
    }
}
