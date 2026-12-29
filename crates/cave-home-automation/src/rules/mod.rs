// SPDX-License-Identifier: Apache-2.0
//! Rules from the text of a file.
//!
//! A family writes its rules the way users of Home Assistant know them:
//! as the list in an `automations.yaml`, described at
//! <https://www.home-assistant.io/docs/automation/yaml/>. [`from_text`] turns
//! that text into rules for the
//! [`AutomationEngine`](crate::automation::AutomationEngine), or into the
//! list of everything a person has to change in it. It opens no file and
//! asks no home: the same text always gives the same answer.
//!
//! ```
//! use cave_home_automation::rules;
//!
//! let text = r#"
//! - alias: "Hot water for the bath"
//!   triggers:
//!     - trigger: numeric_state
//!       entity_id: sensor.boiler
//!       below: 45
//!   actions:
//!     - action: water_heater.turn_on
//!       target:
//!         entity_id: water_heater.boiler
//! "#;
//! let ids = rules::from_text(text).map(|file| {
//!     let ids = file.rules.into_iter().map(|rule| rule.config.id);
//!     ids.collect::<Vec<_>>()
//! });
//! assert_eq!(ids, Ok(vec!["Hot water for the bath".to_owned()]));
//!
//! let problems = rules::from_text(&text.replace("triggers", "trigers"));
//! assert_eq!(
//!     problems.err().map(|problems| problems[0].to_string()).as_deref(),
//!     Some("line 3, rule \"Hot water for the bath\": `trigers` is not a field of a rule; did you \
//!           mean `triggers`?")
//! );
//! ```
//!
//! # What is taken
//!
//! What the engine can do, with the meaning the documentation gives it:
//!
//! | | |
//! |---|---|
//! | rule | `id`, `alias`, `description`, `mode` with `max` and `max_exceeded`, `initial_state`, `variables`, `trigger_variables`, `triggers`, `conditions`, `actions` |
//! | trigger | `state` (`from`, `to`, `not_from`, `not_to`, `attribute`), `numeric_state` (`above`, `below`, `attribute`, `value_template`), `template`, these three with `for`; `time` (`at` as a time, an entity or a template, `weekday`), `time_pattern`, `event` (`event_type`, `event_data`, `context`), `sun` (`event`, `offset`), `zone` (`zone`, `event`), `calendar` (`event`, `offset`), `homeassistant`; `light.turned_on` and the others that go from one state to another; each with `id`, `alias`, `variables` |
//! | condition | `state` (`match`, `for`, `attribute`), `numeric_state`, `time`, `template`, `trigger`, `sun`, `zone`, `and`, `or`, `not`, their short forms, `light.is_on` and its like |
//! | step | `action` (`target`, `data`, `response_variable`), `delay`, `wait_template`, `wait_for_trigger`, `choose`, `if`, `repeat` (`count`, `while`, `until`, `for_each`), `parallel`, `sequence`, `variables`, `event`, `scene`, `stop`, a condition; `continue_on_error` on each |
//! | any part | `enabled`, also as a template |
//!
//! The older names `trigger`, `condition` and `action` of a rule, `platform`
//! and `service` are taken as well, one thing where a list is expected, and
//! `entity_id` next to `service` or among its data.
//!
//! # What is not taken
//!
//! Everything else is a [`Problem`]: a slip, or something that Home Assistant
//! can do and a home here cannot do yet ([`NotYet`]). With one problem there
//! are no rules, because a home that runs half of what a person wrote does
//! something nobody has written.
//!
//! Those are the triggers and conditions that go by a device or a message from
//! outside, floors and labels as a target and the id of a device (it is another
//! one after every start of a home, so a template has to look it up),
//! blueprints, and other files (`!include`, `!secret`).
//!
//! Fields that change nothing here are taken, and a [`Note`] says so: `trace`
//! and `hide_entity` of a rule, `max` of one that runs once at a time, `alias`
//! of a condition, a step and an option, `note` wherever it can stand,
//! `metadata` of a step, `response_variable` of `stop`, and
//! `continue_on_timeout` without a `timeout`.
//!
//! What Home Assistant does not take any more, and a home here has taken, goes on
//! as before: with one problem there are no rules, so a newer program would take
//! all of them away.
//!
//! # Texts without quotes
//!
//! `on` and `off` as a state are the states `on` and `off`, although YAML 1.1
//! reads them as yes and no, and `at: 17:30` is a time of day, of which it
//! would make a number. Where such a text can really mean two things (`on`
//! among the data of an action, `delay: 5:00`, `code: 0123`), the person is
//! asked.
//!
//! # Templates
//!
//! They give the answers they give in Home Assistant. A state is a text there
//! as well, so `states('sensor.cellar') > 65` is told: `| float(0)` makes a
//! number of it. What cannot be seen without the states ends in an error when
//! the template runs, and a condition with an error is not met.
//!
//! They know the states, the variables of the rule, `trigger`, `this`, `wait`,
//! `repeat` and `context`, and the rooms and devices of a home that has them.
//! One that a trigger or a wait asks is asked again when what it has looked at
//! changes, and every minute if it asks for the time. One that goes through all
//! lamps or all entities is asked once a second at most (in Home Assistant once
//! a minute for all entities).
//!
//! # Rules that look at rules
//!
//! A rule is an entity (`automation.…`), and each of its runs changes that. A
//! rule for every change at home (`event_type: state_changed`) is not started
//! by the runs of rules, unless it names such an entity in `event_data`, and
//! what follows from a run never starts the same rule again by way of these
//! entities. In Home Assistant such rules start each other without an end.
//!
//! # Two lamps that go together
//!
//! Rules that make each lamp follow the other start each other for ever once
//! the lamps are in different states. Such a rule has to look first whether the
//! other lamp is so already:
//!
//! ```yaml
//! - triggers: { trigger: state, entity_id: light.desk, to: ["on", "off"] }
//!   conditions: "{{ not is_state('light.shelf', trigger.to_state.state) }}"
//!   actions:
//!     - action: "light.turn_{{ trigger.to_state.state }}"
//!       target: { entity_id: light.shelf }
//! ```
//!
//! A rule that starts itself more than twenty times in a row, by a lamp that it
//! or a rule behind it has switched, each time within ten seconds, does not listen to that lamp for
//! about a second. Everything else starts it as ever, and if the lamp is still
//! as it was last, that starts the rule after the rest. If it goes on in this
//! way for more than thirty rests, one takes a minute from then on, and the log
//! names the rule. Home Assistant lets it go on.
//!
//! The same is so for a group, for events that rules send each other, and for a
//! script in between. A rule that waits a second or more before it goes on, or
//! whose trigger does, is left alone, so that a lamp can blink. A circle through a
//! scene goes on, or through something that only follows a lamp, such as a light
//! sensor.
//!
//! # A rule in two forms
//!
//! [`AutomationConfig::plan`] is what the rule says. Its lists hold the parts
//! of it that are simple enough for them, for whoever looks for the entities
//! and actions in a rule. Without a plan the lists say everything.

mod calendars;
mod conditions;
mod domains;
mod findings;
mod hours;
mod nearest;
mod places;
mod problem;
mod reader;
mod steps;
mod template;
mod triggers;
mod values;
mod yaml;
mod zones;

use crate::automation::AutomationConfig;

pub(crate) use values::LONGEST_WAIT;

pub use problem::{
    Expected, Found, NotYet, Note, Part, Problem, ProblemKind, RuleName, Unreadable,
};

pub use zones::{DEFAULT_RADIUS, Zone, ZoneFile, zones_from_text};

/// The longest text that is read. A home with hundreds of rules needs a
/// fraction of it.
pub const MAX_BYTES: usize = 1024 * 1024;

/// How many blocks can stand inside one another, in the text and in the
/// steps of a rule. A `choose` in a `choose` takes four.
pub const MAX_DEPTH: usize = 64;

/// The rules of a text, and what there is to say about it.
#[derive(Debug, Clone)]
pub struct RuleFile {
    /// In the order of the text. Their ids are all different.
    pub rules: Vec<Rule>,
    pub notes: Vec<Note>,
}

/// A rule as it stands in a text.
#[derive(Debug, Clone)]
pub struct Rule {
    /// For [`AutomationEngine::register`](crate::automation::AutomationEngine::register).
    ///
    /// A rule without an `id` gets its alias as its id, and one without an
    /// alias its place in the list (`rule 3`). Such an id is another one
    /// after the alias or the order has changed.
    pub config: AutomationConfig,
    /// What a person wrote about the rule.
    pub description: Option<String>,
    /// The line the rule starts in, counted from 1.
    pub line: usize,
}

/// Reads `text` as a list of rules. An empty text is an empty list.
///
/// # Errors
/// Everything that is wrong with the text, by line; never an empty list. Up
/// to 1000 problems are told.
pub fn from_text(text: &str) -> Result<RuleFile, Vec<Problem>> {
    let mut found = findings::Findings::default();
    let document = readable(text, &mut found)?;
    let rules = reader::rules(&document, &mut found);
    let notes = found.finish(&document.items)?;
    Ok(RuleFile { rules, notes })
}

/// The tree of `text`, unless that is longer than anything that is read.
fn readable(text: &str, found: &mut findings::Findings) -> Result<yaml::Document, Vec<Problem>> {
    if text.len() > MAX_BYTES {
        return Err(vec![Problem {
            line: 1,
            rule: None,
            kind: ProblemKind::TooLong,
        }]);
    }
    Ok(yaml::read(text, found))
}

/// A piece of the text for a message: in one line, and not longer than a
/// person reads.
fn cut(text: &str) -> String {
    const LONGEST: usize = 60;
    let mut piece: String = text
        .chars()
        .take(LONGEST)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().nth(LONGEST).is_some() {
        piece.push('…');
    }
    piece
}
