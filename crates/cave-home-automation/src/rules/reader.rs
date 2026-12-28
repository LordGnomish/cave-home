// SPDX-License-Identifier: Apache-2.0
//! From the tree of values to rules: the fields of a rule, and what all its
//! parts have in common.
//!
//! Every part says in a [`Shape`] which fields it has: those that are read,
//! those that change nothing here and those the engine cannot do yet. A
//! field that is in none of the three is a slip, never a silence.
//!
//! A function that tells a problem goes on reading, so that a person gets
//! all of them at once. What it returns then is of no use, and nobody uses
//! it: with one problem there are no rules ([`super::from_text`]).

use std::collections::{BTreeSet, HashMap};

use crate::automation::AutomationConfig;
use crate::automation::plan::Plan;
use crate::state::valid_entity_id;
use crate::template::Names;

use super::findings::{Findings, Place, Read, Told};
use super::nearest::nearest;
use super::problem::{Expected, Found, NotYet, Part, ProblemKind, Unreadable};
use super::values::{
    has_invisible, has_leading_zero, has_printed_quotes, is_template, number, yes_or_no,
};
use super::yaml::{Document, Field, Node, Value};
use super::{Rule, cut, template};

/// The most triggers and compared states in one text, each pair of a list
/// with another list counted. `entity_id`, `from` and `to` with a hundred
/// entries each are a million triggers in a few lines.
const MAX_PAIRS: usize = 100_000;

const MODES: [&str; 4] = ["single", "restart", "queued", "parallel"];

/// The fields of a part (<https://www.home-assistant.io/docs/automation/yaml/>
/// and the page of each trigger, condition and building block).
pub(super) struct Shape {
    pub part: Part,
    pub fields: &'static [&'static str],
    /// Older names of fields, each with the one it has today.
    pub older: &'static [(&'static str, &'static str)],
    /// Fields that change nothing here.
    pub no_effect: &'static [&'static str],
    pub not_yet: &'static [(&'static str, NotYet)],
}

const RULE: Shape = Shape {
    part: Part::Rule,
    fields: &[
        "id",
        "alias",
        "description",
        "mode",
        "max",
        "max_exceeded",
        "initial_state",
        "variables",
        "trigger_variables",
        "triggers",
        "conditions",
        "actions",
    ],
    older: &[
        ("trigger", "triggers"),
        ("condition", "conditions"),
        ("action", "actions"),
    ],
    no_effect: &["trace", "hide_entity"],
    not_yet: &[("use_blueprint", NotYet::Blueprint)],
};

/// The fields a part was given, under the names they have today.
pub(super) struct Given<'n> {
    pub at: Place,
    pub part: Part,
    fields: Vec<(&'static str, &'n Field)>,
    /// Fields that are not missing: a misspelt one meant them, or something
    /// that is not possible yet stands in their place.
    meant: Vec<&'static str>,
}

impl<'n> Given<'n> {
    pub(super) fn get(&self, name: &str) -> Option<&'n Field> {
        self.fields
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, field)| *field)
    }
}

/// A value, the field it belongs to, and the place to name when it is wrong.
#[derive(Clone, Copy)]
pub(super) struct Spot<'n> {
    pub name: &'n str,
    pub at: Place,
    pub node: &'n Node,
}

impl<'n> Spot<'n> {
    pub(super) const fn item(self, node: &'n Node) -> Self {
        Self {
            name: self.name,
            at: node.at,
            node,
        }
    }
}

impl<'n> From<&'n Field> for Spot<'n> {
    fn from(field: &'n Field) -> Self {
        Self {
            name: &field.name,
            at: field.at,
            node: &field.value,
        }
    }
}

pub(super) struct Reader<'f> {
    pub found: &'f mut Findings,
    names: Names,
    /// The variables of the rule that is read, those of its blocks as well.
    variables: BTreeSet<String>,
    pairs: usize,
    /// It reads a trigger that a step waits for, which knows what has started
    /// the rule.
    pub(super) is_in_run: bool,
}

/// When a template is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Asked {
    /// While the rule is at work, or its triggers are.
    InRun,
    /// Once, when the home begins to follow the rule: without its states.
    Before,
    /// There can be no template.
    Never,
}

/// What the engine itself gives to the templates of a rule.
const GIVEN: [&str; 5] = ["trigger", "this", "context", "wait", "repeat"];

/// The rules of `document`.
pub(super) fn rules(document: &Document, found: &mut Findings) -> Vec<Rule> {
    let Some(root) = &document.root else {
        return Vec::new();
    };
    let items = match &root.value {
        Value::List(items) => items,
        Value::Nothing | Value::Unusable => return Vec::new(),
        Value::Fields(fields) => {
            let field = fields.first().map(|field| cut(&field.name));
            found.tell(root.at, ProblemKind::NotAList { field });
            return Vec::new();
        }
        Value::Text { .. } => {
            found.tell(root.at, ProblemKind::NotAList { field: None });
            return Vec::new();
        }
    };
    let mut reader = Reader::new(found);
    let mut rules = Vec::new();
    for item in items {
        if reader.found.is_full() {
            break;
        }
        rules.extend(reader.rule(item));
    }
    reader.identify(rules)
}

/// A rule before every other one is known, and so without its final id.
struct Draft {
    rule: Rule,
    id: Option<Place>,
}

impl<'f> Reader<'f> {
    pub(super) fn new(found: &'f mut Findings) -> Self {
        Self {
            found,
            names: Names::new(),
            variables: BTreeSet::new(),
            pairs: 0,
            is_in_run: false,
        }
    }
}

impl Reader<'_> {
    fn rule(&mut self, node: &Node) -> Option<Draft> {
        if !self.is_part(node, Part::Rule) {
            return None;
        }
        let given = self.given(node, &RULE);
        let id = given.get("id").map(Spot::from);
        let id = id.and_then(|spot| self.id(spot).ok().map(|id| (id, spot.at)));
        let mut words = |name| {
            let text = self.text(given.get(name)?.into()).ok()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let alias = words("alias");
        let description = words("description");
        self.variables = GIVEN.map(str::to_owned).into();
        variables_in(node, &mut self.variables);
        let mut plan = Plan::default();
        self.beside(&given, &mut plan);
        let named = self.named(&given, "variables", Asked::InRun);
        plan.variables = named.unwrap_or_default();
        let named = self.named(&given, "trigger_variables", Asked::Before);
        plan.trigger_variables = named.unwrap_or_default();
        let enabled = given
            .get("initial_state")
            .is_none_or(|field| self.yes_or_no(field.into()).unwrap_or(true));
        // A blueprint brings its triggers and actions along.
        let is_whole = node.field("use_blueprint").is_none();
        if is_whole || given.get("triggers").is_some() {
            if let Ok(field) = self.need(&given, "triggers") {
                plan.triggers = self.triggers(field.into());
            }
        }
        plan.conditions = given
            .get("conditions")
            .map(|field| self.conditions(field.into()))
            .unwrap_or_default();
        if is_whole || given.get("actions").is_some() {
            if let Ok(field) = self.need(&given, "actions") {
                plan.steps = self.some_steps(field.into(), 0);
            }
        }
        let plan = plan.simplified();
        let (triggers, conditions, actions) = plan.lists();
        // A rule that its lists say as well needs no more than them.
        let is_simple = Plan::of_lists(&triggers, &conditions, &actions).is_same(&plan);
        let plan = (!is_simple).then(|| Box::new(plan));
        let (id, place) = id.unzip();
        Some(Draft {
            rule: Rule {
                config: AutomationConfig {
                    id: id.unwrap_or_default(),
                    alias,
                    triggers,
                    conditions,
                    actions,
                    enabled,
                    plan,
                },
                description,
                line: node.at.line,
            },
            id: place,
        })
    }

    /// Gives every rule an id of its own: the one that is written, or its
    /// alias, or its place in the list, with a number behind it if another
    /// rule has that already.
    fn identify(&mut self, drafts: Vec<Draft>) -> Vec<Rule> {
        let mut lines: HashMap<String, usize> = HashMap::new();
        for draft in &drafts {
            let Some(at) = draft.id else { continue };
            let id = &draft.rule.config.id;
            if let Some(&first_line) = lines.get(id) {
                let id = cut(id);
                self.found.tell(at, ProblemKind::SameId { id, first_line });
            } else {
                lines.insert(id.clone(), at.line);
            }
        }
        let mut taken: BTreeSet<String> = lines.into_keys().collect();
        // The number each name has got to.
        let mut numbers: HashMap<String, usize> = HashMap::new();
        let mut rules = Vec::with_capacity(drafts.len());
        for (index, draft) in drafts.into_iter().enumerate() {
            let mut rule = draft.rule;
            if draft.id.is_none() {
                let place = || format!("rule {}", index + 1);
                let name = rule.config.alias.clone().unwrap_or_else(place);
                let mut id = name.clone();
                let number = numbers.entry(name.clone()).or_insert(1);
                while !taken.insert(id.clone()) {
                    *number += 1;
                    id = format!("{name} ({number})");
                }
                rule.config.id = id;
            }
            rules.push(rule);
        }
        rules
    }

    fn id(&mut self, spot: Spot<'_>) -> Read<String> {
        let id = self.text(spot)?.trim();
        if id.is_empty() {
            return Err(self.empty(spot));
        }
        Ok(id.to_owned())
    }

    /// One of the words for a mode.
    pub(super) fn mode<'n>(&mut self, spot: Spot<'n>) -> Read<&'n str> {
        let mode = self.word(spot)?;
        if MODES.contains(&mode) {
            return Ok(mode);
        }
        let problem = ProblemKind::WrongWord {
            field: "mode",
            word: cut(mode),
            words: &MODES,
            nearest: nearest(mode, MODES),
        };
        Err(self.tell(spot.at, problem))
    }

    pub(super) fn tell(&mut self, at: Place, kind: ProblemKind) -> Told {
        self.found.tell(at, kind)
    }

    /// Whether `node` is a block of fields, which every part is.
    pub(super) fn is_part(&mut self, node: &Node, part: Part) -> bool {
        let found = match &node.value {
            Value::Fields(_) => return true,
            Value::Unusable => return false,
            Value::Nothing => Found::Nothing,
            Value::Text { text, .. } => Found::Text(cut(text)),
            Value::List(_) => Found::List,
        };
        self.tell(node.at, ProblemKind::NotAPart { part, found });
        false
    }

    /// Sorts the fields of `node` by what `shape` says about them.
    pub(super) fn given<'n>(&mut self, node: &'n Node, shape: &Shape) -> Given<'n> {
        let mut given = Given {
            at: node.at,
            part: shape.part,
            fields: Vec::new(),
            meant: Vec::new(),
        };
        let Value::Fields(fields) = &node.value else {
            return given;
        };
        for field in fields {
            let is = |name: &&'static str| *name == field.name;
            if let Some(name) = shape.fields.iter().copied().find(is) {
                given.fields.push((name, field));
            } else if let Some(&(old, new)) = shape.older.iter().find(|(old, _)| is(old)) {
                if node.field(new).is_some() {
                    self.tell(field.at, ProblemKind::TwoNames { old, new });
                } else {
                    given.fields.push((new, field));
                }
            } else if let Some(name) = shape.no_effect.iter().copied().find(is) {
                self.found.note(shape.part, name, field.at.line);
            } else if let Some((_, what)) = shape.not_yet.iter().find(|(name, _)| is(name)) {
                self.tell(field.at, ProblemKind::NotYet(what.clone()));
            } else {
                given.meant.extend(self.unknown_field(field, shape));
            }
        }
        given
    }

    /// Tells about a field `shape` does not have, and returns the one that
    /// was meant.
    fn unknown_field(&mut self, field: &Field, shape: &Shape) -> Option<&'static str> {
        if self.found.is_full() {
            return None;
        }
        let nearest = if shape.part == Part::Rule && field.name == "enabled" {
            // Every other part is turned off with `enabled`.
            Some("initial_state")
        } else {
            let names = shape.fields.iter().chain(shape.no_effect).copied();
            let older = shape.older.iter().map(|(old, _)| *old);
            let not_yet = shape.not_yet.iter().map(|(name, _)| *name);
            nearest(&field.name, names.chain(older).chain(not_yet))
        };
        let problem = ProblemKind::UnknownField {
            field: cut(&field.name),
            part: shape.part,
            nearest,
        };
        self.tell(field.at, problem);
        let newer = shape.older.iter().find(|(old, _)| Some(*old) == nearest);
        newer.map(|(_, new)| *new).or(nearest)
    }

    /// For a part that does not say what kind it is: the first field that is
    /// nearly one of `kinds`, or else that `field` is missing.
    pub(super) fn no_kind(
        &mut self,
        node: &Node,
        part: Part,
        field: &'static str,
        kinds: &'static [&'static str],
    ) -> Told {
        if let Value::Fields(fields) = &node.value {
            for slip in fields.iter().take(100) {
                if let Some(nearest) = nearest(&slip.name, kinds.iter().copied()) {
                    let problem = ProblemKind::UnknownField {
                        field: cut(&slip.name),
                        part,
                        nearest: Some(nearest),
                    };
                    return self.tell(slip.at, problem);
                }
            }
        }
        self.tell(node.at, ProblemKind::Missing { field, part })
    }

    pub(super) fn need<'n>(&mut self, given: &Given<'n>, name: &'static str) -> Read<&'n Field> {
        if let Some(field) = given.get(name) {
            return Ok(field);
        }
        if given.meant.contains(&name) {
            return Err(Findings::told_before());
        }
        let missing = ProblemKind::Missing {
            field: name,
            part: given.part,
        };
        Err(self.tell(given.at, missing))
    }

    /// Whether there is one of `names`, or more.
    pub(super) fn need_one(
        &mut self,
        given: &Given<'_>,
        names: &'static [&'static str],
    ) -> Read<()> {
        if names.iter().any(|name| given.get(name).is_some()) {
            return Ok(());
        }
        if names.iter().any(|name| given.meant.contains(name)) {
            return Err(Findings::told_before());
        }
        let missing = ProblemKind::MissingOneOf {
            fields: names,
            part: given.part,
        };
        Err(self.tell(given.at, missing))
    }

    /// Whether `enabled: false` turns this part off. It is left out then,
    /// whatever else it says.
    pub(super) fn is_off(&mut self, node: &Node) -> bool {
        let enabled = node.field("enabled").map(Spot::from);
        let enabled = enabled.filter(|spot| match &spot.node.value {
            Value::Text { text, .. } => !is_template(text),
            _ => true,
        });
        enabled.is_some_and(|spot| self.yes_or_no(spot).is_ok_and(|enabled| !enabled))
    }

    /// The template in `enabled`, if one says whether this part counts.
    pub(super) fn enabled(&mut self, given: &Given<'_>, asked: Asked) -> Read<Option<String>> {
        let field = given.get("enabled");
        let enabled = field.map(|field| self.enabled_in(field.into(), asked));
        enabled.unwrap_or(Ok(None))
    }

    pub(super) fn enabled_in(&mut self, spot: Spot<'_>, asked: Asked) -> Read<Option<String>> {
        match &spot.node.value {
            Value::Text { text, .. } if is_template(text) => {
                self.template(spot, "enabled", asked).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// What `read` gives while templates can use `name` as well.
    pub(super) fn with_variable<T>(&mut self, name: &str, read: impl FnOnce(&mut Self) -> T) -> T {
        let is_new = self.variables.insert(name.to_owned());
        let given = read(self);
        if is_new {
            self.variables.remove(name);
        }
        given
    }

    /// Counts what a list makes with another one.
    pub(super) fn spend(&mut self, at: Place, pairs: usize) -> Read<()> {
        self.pairs = self.pairs.saturating_add(pairs);
        if self.pairs > MAX_PAIRS {
            return Err(self.tell(at, ProblemKind::TooMuch));
        }
        Ok(())
    }

    /// The items of a list, or the one thing that stands there without a
    /// dash.
    pub(super) fn items(spot: Spot<'_>) -> &[Node] {
        match &spot.node.value {
            Value::List(items) => items,
            Value::Nothing | Value::Unusable => &[],
            _ => std::slice::from_ref(spot.node),
        }
    }

    /// The same where there has to be something.
    pub(super) fn some_items<'n>(&mut self, spot: Spot<'n>) -> &'n [Node] {
        let items = Self::items(spot);
        if items.is_empty() {
            self.empty(spot);
        }
        items
    }

    /// What `read` finds in a list, which cannot be empty, or in the one thing
    /// that stands there.
    pub(super) fn one_or_more<'n, T>(
        &mut self,
        spot: Spot<'n>,
        read: impl Fn(&mut Self, Spot<'n>) -> Read<T>,
    ) -> Read<Vec<T>> {
        let Value::List(items) = &spot.node.value else {
            return Ok(vec![read(self, spot)?]);
        };
        if items.is_empty() {
            return Err(self.empty(spot));
        }
        // What is wrong with one says nothing about the next.
        let items = items.iter();
        Ok(items
            .filter_map(|item| read(self, spot.item(item)).ok())
            .collect())
    }

    pub(super) fn empty(&mut self, spot: Spot<'_>) -> Told {
        if matches!(spot.node.value, Value::Unusable) {
            return Findings::told_before();
        }
        let field = cut(spot.name);
        self.tell(spot.at, ProblemKind::Empty { field })
    }

    pub(super) fn wrong(&mut self, spot: Spot<'_>, expected: Expected) -> Told {
        let field = cut(spot.name);
        let found = match &spot.node.value {
            Value::Unusable => return Findings::told_before(),
            Value::Text { text, .. } if is_template(text) => {
                return self.tell(spot.at, ProblemKind::NotYet(NotYet::Template { field }));
            }
            Value::Text { text, .. } => Found::Text(cut(text)),
            Value::Nothing => Found::Nothing,
            Value::List(_) => Found::List,
            Value::Fields(_) => Found::Fields,
        };
        let problem = ProblemKind::WrongValue {
            field,
            expected,
            found,
        };
        self.tell(spot.at, problem)
    }

    pub(super) fn text<'n>(&mut self, spot: Spot<'n>) -> Read<&'n str> {
        match &spot.node.value {
            Value::Text { text, .. } => Ok(text),
            _ => Err(self.wrong(spot, Expected::Text)),
        }
    }

    /// A text that has to be there already, without a template.
    pub(super) fn word<'n>(&mut self, spot: Spot<'n>) -> Read<&'n str> {
        Ok(self.exact(spot, Expected::Text)?.0.trim())
    }

    /// A text that is compared letter by letter, and whether it stands
    /// without quotes.
    pub(super) fn exact<'n>(
        &mut self,
        spot: Spot<'n>,
        expected: Expected,
    ) -> Read<(&'n str, bool)> {
        match &spot.node.value {
            Value::Text { text, plain: true } if has_printed_quotes(text) => {
                let text = cut(text);
                Err(self.tell(spot.at, ProblemKind::PrintedQuotes { text }))
            }
            Value::Text { text, .. } if has_invisible(text) => {
                Err(self.tell(spot.at, ProblemKind::Unreadable(Unreadable::Invisible)))
            }
            Value::Text { text, plain } if !is_template(text) => Ok((text, *plain)),
            _ => Err(self.wrong(spot, expected)),
        }
    }

    pub(super) fn yes_or_no(&mut self, spot: Spot<'_>) -> Read<bool> {
        let answer = match &spot.node.value {
            Value::Text { text, .. } => yes_or_no(text),
            _ => None,
        };
        answer.ok_or_else(|| self.wrong(spot, Expected::TrueOrFalse))
    }

    pub(super) fn number(&mut self, spot: Spot<'_>) -> Read<f64> {
        let answer = match &spot.node.value {
            Value::Text { text, plain } => {
                self.has_one_meaning(spot, text, *plain)?;
                number(text)
            }
            _ => None,
        };
        answer.ok_or_else(|| self.wrong(spot, Expected::Number))
    }

    /// `010` without quotes is eight for one reader and ten for the next.
    pub(super) fn has_one_meaning(&mut self, spot: Spot<'_>, text: &str, plain: bool) -> Read<()> {
        if plain && has_leading_zero(text) {
            let text = cut(text);
            return Err(self.tell(spot.at, ProblemKind::NumberOrText { text }));
        }
        Ok(())
    }

    /// The ids of entities: one, several in a list, or several in one text
    /// with commas between them. Each counts once.
    pub(super) fn entity_ids(&mut self, spot: Spot<'_>) -> Read<Vec<String>> {
        let mut ids = Vec::new();
        match &spot.node.value {
            Value::Text { .. } => self.entity_ids_of_text(spot, &mut ids)?,
            Value::List(items) => {
                if items.is_empty() {
                    return Err(self.empty(spot));
                }
                for item in items {
                    // What is wrong with one says nothing about the next.
                    let _ = self.entity_ids_of_text(spot.item(item), &mut ids);
                }
            }
            _ => return Err(self.wrong(spot, Expected::EntityId)),
        }
        Ok(only_once(ids))
    }

    fn entity_ids_of_text(&mut self, spot: Spot<'_>, ids: &mut Vec<String>) -> Read<()> {
        let (text, _) = self.exact(spot, Expected::EntityId)?;
        for id in text.split(',') {
            let id = id.trim().to_ascii_lowercase();
            if !valid_entity_id(&id) {
                let text = cut(text);
                return Err(self.tell(spot.at, ProblemKind::EntityId { text }));
            }
            ids.push(id);
        }
        Ok(())
    }

    /// A template that can be used when it is asked.
    pub(super) fn template(
        &mut self,
        spot: Spot<'_>,
        field: &'static str,
        asked: Asked,
    ) -> Read<String> {
        let Value::Text { text, .. } = &spot.node.value else {
            return Err(self.wrong(spot, Expected::Text));
        };
        if !is_template(text) {
            return Err(self.tell(spot.at, ProblemKind::NoTemplate { field }));
        }
        self.checked(spot.at, text, asked)?;
        Ok(text.clone())
    }

    /// Tells what keeps `template`, which stands at `at`, from being used.
    pub(super) fn checked(&mut self, at: Place, template: &str, asked: Asked) -> Read<()> {
        let before: &[&str] = if self.is_in_run { &[] } else { &GIVEN };
        let names = template::Known {
            names: &self.names,
            variables: &self.variables,
            before: (asked == Asked::Before).then_some(before),
        };
        let mut told = None;
        for problem in template::check(names, template) {
            told = Some(self.tell(at, problem));
        }
        told.map_or(Ok(()), Err)
    }
}

/// The names that `node` and everything in it gives a value.
fn variables_in(node: &Node, names: &mut BTreeSet<String>) {
    match &node.value {
        Value::List(items) => items.iter().for_each(|item| variables_in(item, names)),
        Value::Fields(fields) => {
            for field in fields {
                match (field.name.as_str(), &field.value.value) {
                    ("variables" | "trigger_variables", Value::Fields(own)) => {
                        names.extend(own.iter().map(|named| named.name.clone()));
                    }
                    ("response_variable", Value::Text { text, .. }) => {
                        names.insert(text.trim().to_owned());
                    }
                    _ => {}
                }
                variables_in(&field.value, names);
            }
        }
        _ => {}
    }
}

/// `items` without those that have been there before.
pub(super) fn only_once<T: Ord + Clone>(items: Vec<T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}
