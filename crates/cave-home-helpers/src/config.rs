// SPDX-License-Identifier: Apache-2.0
//! What a home has besides its devices, read from the texts of its files.

use crate::kinds::{KINDS, Kind, Settings};
use crate::problem::{Findings, Problem, cut};
use crate::reader::Block;
use crate::yaml::{self, Node, Value};
use std::collections::HashMap;

/// The text of a file, with the name a person knows it by.
#[derive(Debug, Clone, Copy)]
pub struct Text<'t> {
    name: &'t str,
    content: &'t str,
    /// The section that this file is all of.
    section: Option<&'t str>,
}

impl<'t> Text<'t> {
    /// The text of a `configuration.yaml`: sections with names, `timer:` say.
    /// Those that are for others are left alone.
    #[must_use]
    pub const fn configuration(name: &'t str, text: &'t str) -> Self {
        Self {
            name,
            content: text,
            section: None,
        }
    }

    /// The text of a file that holds what belongs into one `section`, as a
    /// `scripts.yaml` holds the section `script`.
    #[must_use]
    pub const fn section(section: &'t str, name: &'t str, text: &'t str) -> Self {
        Self {
            name,
            content: text,
            section: Some(section),
        }
    }
}

/// What a home has besides its devices: made of texts by [`read`](Self::read),
/// for [`Helpers::start`](crate::Helpers::start).
#[derive(Debug, Clone, Default)]
pub struct Config {
    pub(crate) things: Vec<Thing>,
}

/// One of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    /// `timer`
    pub domain: &'static str,
    /// `bath`, behind the point in its id.
    pub key: String,
    /// What a person calls it.
    pub name: Option<String>,
    pub icon: Option<String>,
    pub settings: Settings,
}

impl Thing {
    /// `timer.bath`
    pub fn id(&self) -> String {
        format!("{}.{}", self.domain, self.key)
    }

    /// What people see: the name, or the key with spaces.
    pub fn shown_name(&self) -> String {
        let name = self.name.clone().filter(|name| !name.trim().is_empty());
        name.unwrap_or_else(|| self.key.replace('_', " "))
    }
}

/// Where something was read, for one that is there twice.
type Places = HashMap<(&'static str, String), (String, usize)>;

impl Config {
    /// Read `texts`. A home that does half of what a person wrote does
    /// something nobody has written, so with one problem there is no
    /// configuration.
    ///
    /// # Errors
    /// Everything that is wrong with the texts, in the order of the texts and
    /// their lines.
    pub fn read(texts: &[Text<'_>]) -> Result<Self, Vec<Problem>> {
        let mut config = Self::default();
        let mut places = Places::new();
        let mut problems = Vec::new();
        let given: Vec<&str> = texts.iter().filter_map(|text| text.section).collect();
        for text in texts {
            let mut found = Findings::new(text.name);
            match yaml::read(text.content) {
                Err((line, why)) => found.tell(line, why),
                Ok(None) => {}
                Ok(Some(root)) => match text.section {
                    Some(section) => config.section(section, &root, &mut places, &mut found),
                    None => config.sections(&root, &given, &mut places, &mut found),
                },
            }
            found.problems.sort_by_key(|problem| problem.line);
            problems.append(&mut found.problems);
        }
        if problems.is_empty() {
            Ok(config)
        } else {
            Err(problems)
        }
    }

    /// The ids of everything in it, `timer.bath` say.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.things.iter().map(Thing::id).collect()
    }

    fn sections(&mut self, root: &Node, given: &[&str], places: &mut Places, found: &mut Findings) {
        let Value::Fields(sections) = &root.value else {
            let what = "a configuration has sections, each with its name and a colon: `timer:` say";
            found.tell(root.line, what);
            return;
        };
        for section in sections {
            // `timer upstairs:` is one more section `timer`.
            let name = section.name.split(' ').next().unwrap_or_default();
            // `script: !include scripts.yaml`, and here is that file.
            let is_elsewhere =
                matches!(section.value.value, Value::Tagged { .. }) && given.contains(&name);
            if !is_elsewhere {
                self.section(name, &section.value, places, found);
            }
        }
    }

    fn section(&mut self, name: &str, node: &Node, places: &mut Places, found: &mut Findings) {
        let Some(kind) = KINDS.iter().find(|kind| kind.domain == name) else {
            return;
        };
        let entries = match &node.value {
            Value::Nothing => return,
            Value::Fields(entries) => entries,
            Value::Tagged { tag, text } => {
                let what = format!("the file of `{} {}` is not here", cut(tag), cut(text));
                found.tell(node.line, what);
                return;
            }
            _ => {
                let what = format!("below `{}:` belong names, each with a colon", kind.domain);
                found.tell(node.line, what);
                return;
            }
        };
        for entry in entries {
            found.part = Some(format!("{} \"{}\"", kind.domain, cut(&entry.name)));
            if is_key(&entry.name) {
                let place = (found.file.clone(), entry.line);
                let id = (kind.domain, entry.name.clone());
                if let Some((file, line)) = places.insert(id, place) {
                    let what =
                        format!("there is one with this name already, in {file}, line {line}");
                    found.tell(entry.line, what);
                }
            } else {
                let what = "a name here has small letters from a to z, digits, and one `_` between \
                            two of them";
                found.tell(entry.line, what);
            }
            if let Some(thing) = read_thing(kind, &entry.name, &entry.value, found) {
                self.things.push(thing);
            }
            found.part = None;
        }
    }
}

fn read_thing(kind: &Kind, key: &str, node: &Node, found: &mut Findings) -> Option<Thing> {
    let article = format!("{} {}", kind.article, kind.domain);
    let mut known = vec!["name", "icon"];
    known.extend(kind.settings);
    let mut block = Block::of(node, &article, &known, found)?;
    // With nothing below it, the line of the name is the one to look at.
    if matches!(node.value, Value::Nothing) {
        block.line = node.line;
    }
    let (name, icon) = (block.text("name", found), block.icon(found));
    Some(Thing {
        domain: kind.domain,
        key: key.to_owned(),
        name,
        icon,
        settings: (kind.read)(&block, found)?,
    })
}

/// `cv.slug`
fn is_key(name: &str) -> bool {
    let is_part = |part: &str| {
        let mut bytes = part.bytes();
        !part.is_empty() && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    name.split('_').all(is_part)
}
