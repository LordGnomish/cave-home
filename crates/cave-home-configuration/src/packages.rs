// SPDX-License-Identifier: Apache-2.0
//! Packages: what is about one thing stands in one place, everything about the
//! kitchen say, and not with the sections of `configuration.yaml`
//! (<https://www.home-assistant.io/docs/configuration/packages/>, and
//! `merge_packages_config` in `config.py` of Home Assistant).
//!
//! They stand in `homeassistant`, each with a name of its own and with sections
//! below that. Everything in them comes into the sections of the home: a list goes
//! on with theirs, and their fields come into a block. Whoever reads a section then
//! does not see that it is from several places, but each value knows its own.
//!
//! # A mistake
//!
//! One field cannot have two values. That is a mistake of its section, as every
//! other one that is in a section. If a package cannot be read, or stands where
//! nobody finds its sections, nobody can tell what is in the home: then nothing of
//! the file counts.

use crate::node::{Field, Node, Value};
use crate::problem::{Place, Problem, each_once, shown};
use crate::{Section, name_and_label};

/// The section with the packages in it, and the field.
pub const HOME: &str = "homeassistant";
pub const PACKAGES: &str = "packages";

/// The sections that are lists. In each other one is a block of fields.
///
/// Those that Home Assistant has are in `tests/compared/lists.json`, and the others
/// are of this home alone.
const LISTS: [&str; 47] = [
    "air_quality",
    "alarm_control_panel",
    "automation",
    "binary_sensor",
    "button",
    "calendar",
    "climate",
    "cover",
    "date",
    "datetime",
    "device_tracker",
    "esphome",
    "event",
    "fan",
    "generic_hygrostat",
    "geo_location",
    "humidifier",
    "image",
    "lawn_mower",
    "light",
    "lock",
    "media_player",
    "notify",
    "number",
    "opengarage",
    "opensprinkler",
    "panel_custom",
    "person",
    "remote",
    "scene",
    "select",
    "sensor",
    "siren",
    "songpal",
    "switch",
    "template",
    "text",
    "time",
    "timer_list",
    "todo",
    "update",
    "vacuum",
    "valve",
    "water_heater",
    "weather",
    "wled",
    "zone",
];

/// The sections of a home with those of its packages in them.
pub struct Together {
    pub sections: Vec<Section>,
    /// What there is to know about the packages, and no mistake.
    pub notes: Vec<Problem>,
}

/// What is in a file that is usual for a section, `None` without one.
pub type Usual = Option<Result<Node, Vec<Problem>>>;

/// Puts the packages into `sections`. If one of them has a section that the home does
/// not have, `usual` may know a file with more for it.
///
/// The error is everything that a person has to change, if nobody can tell what is
/// in the packages.
pub fn put_together(
    mut sections: Vec<Section>,
    mut usual: impl FnMut(&str) -> Usual,
) -> Result<Together, Vec<Problem>> {
    let mut problems = Vec::new();
    let packages = taken_out(&mut sections, &mut problems);
    let mut notes = Vec::new();
    let own: Vec<String> = sections.iter().map(|one| one.name.clone()).collect();
    let mut asked: Vec<String> = Vec::new();
    for package in packages {
        for field in sections_of(package, &mut problems) {
            let (name, _) = name_and_label(&field.name);
            if name == HOME {
                let what = format!(
                    "`{HOME}` does nothing in a package; what your home is called and where it is \
                     stands in {}",
                    crate::FILE_NAME
                );
                notes.push(Problem::new(&field.place, what));
                continue;
            }
            let is_new = |names: &[String]| !names.iter().any(|known| known == name);
            if is_new(&own) && is_new(&asked) {
                asked.push(name.to_owned());
                if let Some(content) = usual(name) {
                    let place = match &content {
                        Ok(node) => Some(&node.place),
                        Err(problems) => problems.first().map(Problem::place),
                    };
                    let place = place.unwrap_or(&field.place).clone();
                    sections.push(Section::new(name, place, content));
                }
            }
            put_in(&mut sections, field);
        }
    }
    if problems.is_empty() {
        return Ok(Together { sections, notes });
    }
    let of_sections = sections.into_iter().filter_map(|one| one.content.err());
    problems.extend(of_sections.flatten());
    Err(each_once(problems))
}

/// The packages that stand in the section about the home. It does not have them any
/// more after this.
fn taken_out(sections: &mut [Section], problems: &mut Vec<Problem>) -> Vec<Field> {
    let is_the_home = |one: &&mut Section| one.name == HOME && one.label.is_none();
    let Some(home) = sections.iter_mut().find(is_the_home) else {
        return Vec::new();
    };
    let fields = match &mut home.content {
        Err(mistakes) if home.may_have_packages => {
            problems.extend(mistakes.iter().cloned());
            return Vec::new();
        }
        Ok(Node {
            value: Value::Fields(fields),
            ..
        }) => fields,
        _ => return Vec::new(),
    };
    let Some(at) = fields.iter().position(|field| field.name == PACKAGES) else {
        return Vec::new();
    };
    let packages = fields.remove(at);
    // The text of a file has them still.
    home.file = None;
    match packages.value.value {
        Value::Fields(packages) => packages,
        Value::Nothing => Vec::new(),
        _ => {
            let what = format!(
                "`{PACKAGES}` needs a name for each of them, as in `{PACKAGES}: \
                 !include_dir_named packages`"
            );
            problems.push(Problem::new(&packages.place, what));
            Vec::new()
        }
    }
}

/// What is in a package, unless something is wrong with it as a whole.
fn sections_of(package: Field, problems: &mut Vec<Problem>) -> Vec<Field> {
    let name = &package.name;
    let mut tell = |place: &Place, what: String| {
        problems.push(Problem::new(place, what));
        Vec::new()
    };
    if plain_word(name).as_ref() != Some(name) {
        let meant = plain_word(name).map_or_else(String::new, |word| format!(", as in `{word}`"));
        let what = format!(
            "`{}` cannot be the name of a package; it has small letters, digits and `_` only{meant}",
            shown(name)
        );
        return tell(&package.place, what);
    }
    match package.value.value {
        Value::Fields(sections) => sections,
        Value::Nothing => Vec::new(),
        _ => tell(
            &package.value.place,
            "a package has sections, each with its name and a colon, as in `automation:`"
                .to_owned(),
        ),
    }
}

/// `name` in small letters and digits with single `_` between them. `None` if that
/// would be another word.
fn plain_word(name: &str) -> Option<String> {
    if !name.is_ascii() {
        return None;
    }
    let words = name.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    let word = words.join("_").to_ascii_lowercase();
    (!word.is_empty()).then_some(word)
}

/// What two values are together, or what a person has to change in one of them.
type Both = Result<Node, Vec<Problem>>;

/// Puts the section `field` of a package into the one with its name and label.
fn put_in(sections: &mut Vec<Section>, field: Field) {
    let is_a_list = LISTS.contains(&name_and_label(&field.name).0);
    let Some(section) = sections.iter_mut().find(|one| one.is_called(&field.name)) else {
        let content = if is_a_list {
            as_list(field.value)
        } else {
            without_empty_items(field.value)
        };
        sections.push(Section::new(&field.name, field.place, Ok(content)));
        return;
    };
    section.file = None;
    let Ok(first) = &section.content else {
        // What is wrong there is told, and nobody reads the rest.
        return;
    };
    let is_block = |node: &Node| matches!(node.value, Value::Fields(_) | Value::Nothing);
    let first = first.clone();
    section.content = if is_a_list || matches!(first.value, Value::List(_)) {
        list_of_both(first, field.value)
    } else if matches!(first.value, Value::Nothing) {
        Ok(without_empty_items(field.value))
    } else if is_block(&first) && is_block(&field.value) {
        block_of_both(first, field.value)
    } else {
        let what = format!("this has to be a block of fields, as in {}", first.place);
        Err(vec![Problem::new(&field.place, what)])
    };
}

/// A list with everything in `first`, and then in `more`.
fn list_of_both(first: Node, more: Node) -> Both {
    if first.items().is_empty() {
        return Ok(as_list(more));
    }
    if more.items().is_empty() {
        return Ok(as_list(first));
    }
    let is_of_a_secret =
        |node: &Node| node.origin.is_some() && matches!(node.value, Value::List(_));
    if is_of_a_secret(&first) || is_of_a_secret(&more) {
        return Err(vec![one_is_a_secret(&first, &more)]);
    }
    let both = Node::list_of(&[&first, &more]);
    Ok(as_list(both.unwrap_or(first)))
}

/// A block with the fields of `first`, and those of `more`.
fn block_of_both(first: Node, more: Node) -> Both {
    if first.origin.is_some() || more.origin.is_some() {
        return Err(vec![one_is_a_secret(&first, &more)]);
    }
    let place = first.place.clone();
    let mut fields = first.into_fields();
    let mut problems = Vec::new();
    for field in more.into_fields() {
        let Some(own) = fields.iter_mut().find(|own| own.name == field.name) else {
            fields.push(Field {
                value: without_empty_items(field.value),
                ..field
            });
            continue;
        };
        match field_of_both(own, field) {
            Ok(value) => own.value = value,
            Err(more) => problems.extend(more),
        }
    }
    if problems.is_empty() {
        Ok(Node::of(place, Value::Fields(fields)))
    } else {
        Err(problems)
    }
}

/// The value of a field that stands in two places. There can be one of them only,
/// unless both have a block, or one goes on with the list of the other.
fn field_of_both(first: &Field, more: Field) -> Both {
    let own = first.value.clone();
    match (&own.value, &more.value.value) {
        (Value::Nothing, _) => Ok(without_empty_items(more.value)),
        (_, Value::List(_)) => list_of_both(own, more.value),
        (Value::Fields(_), Value::Fields(_)) => block_of_both(own, more.value),
        _ => {
            let what = format!(
                "`{}` stands here a second time; the first one is in {}",
                shown(&more.name),
                first.place
            );
            Err(vec![Problem::new(&more.place, what)])
        }
    }
}

/// A part of a secret has no name by which the home could write into its copy where
/// it comes from.
fn one_is_a_secret(first: &Node, more: &Node) -> Problem {
    let what = format!(
        "this cannot be put together with what stands in {}, because one of the two is a secret",
        first.place
    );
    Problem::new(&more.place, what)
}

/// `node` as a list: one thing is a list of one. It is without items that are empty,
/// which come from files without anything in them.
fn as_list(node: Node) -> Node {
    if node.origin.is_some() && !matches!(node.value, Value::Text { .. }) {
        return node;
    }
    let is_something = |item: &&Node| match &item.value {
        Value::Nothing => false,
        Value::Text { .. } => true,
        Value::List(items) => !items.is_empty(),
        Value::Fields(fields) => !fields.is_empty(),
    };
    let items = node.items().iter().filter(is_something).cloned();
    Node::of(node.place.clone(), Value::List(items.collect()))
}

/// `node` without the empty items of its lists, and of those of its blocks.
fn without_empty_items(node: Node) -> Node {
    if node.origin.is_some() {
        return node;
    }
    match node.value {
        Value::List(_) => as_list(node),
        Value::Fields(fields) => {
            let fields = fields.into_iter().map(|field| Field {
                value: without_empty_items(field.value),
                ..field
            });
            Node::of(node.place, Value::Fields(fields.collect()))
        }
        _ => node,
    }
}

#[cfg(test)]
mod tests {
    use super::LISTS;
    use serde_json::Value;

    /// Those of this home alone, which Home Assistant does not read from a file.
    const OWN: [&str; 4] = ["esphome", "opengarage", "opensprinkler", "wled"];

    #[test]
    fn the_lists_are_those_of_home_assistant_and_our_own() -> Result<(), serde_json::Error> {
        let answers = include_str!("../tests/compared/lists.json");
        let answers: Value = serde_json::from_str(answers)?;
        let there = answers["cases"]["lists"].as_array().into_iter().flatten();
        let mut names: Vec<&str> = there.filter_map(Value::as_str).chain(OWN).collect();
        names.sort_unstable();
        assert_eq!(names, LISTS);
        Ok(())
    }
}
