// SPDX-License-Identifier: Apache-2.0
//! What a home has besides its devices, read from the texts of its files.

use crate::kinds::{Form, KINDS, Settings};
use crate::problem::{Findings, Problem, cut};
use crate::reader::Block;
use crate::yaml::{self, Node, Value};
use std::collections::{BTreeSet, HashMap};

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
    /// The sections of which nobody knows what is in them.
    pub(crate) not_read: BTreeSet<String>,
}

/// One of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    /// `timer`
    pub domain: &'static str,
    /// What tells it from the others of its domain for ever: in most cases the
    /// name it has in the file.
    pub key: String,
    /// `bath`, behind the point in its id.
    pub object_id: String,
    /// What a person calls it.
    pub name: Option<String>,
    pub icon: Option<String>,
    pub settings: Settings,
    /// Whether a service has made it, so that it ends with the home.
    pub is_made: bool,
}

impl Thing {
    /// What it is written down with, `timer.bath` say.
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
type Places = HashMap<String, (String, usize)>;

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

    /// This and what is in `other`, which has been read from other sections.
    #[must_use]
    pub fn and(mut self, mut other: Self) -> Self {
        self.things.append(&mut other.things);
        self.not_read.append(&mut other.not_read);
        self
    }

    /// Nobody could read `section`, `timer` say. What the home has of it is not
    /// removed and not forgotten: it may be there again when somebody has
    /// corrected that.
    pub fn is_not_read(&mut self, section: impl Into<String>) {
        self.not_read.insert(section.into());
    }

    /// The ids of everything in it, `timer.bath` say.
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        let ids = self.things.iter();
        ids.map(|thing| format!("{}.{}", thing.domain, thing.object_id))
            .collect()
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
        if let Value::Tagged { tag, text } = &node.value {
            let what = format!("the file of `{} {}` is not here", cut(tag), cut(text));
            found.tell(node.line, what);
            return;
        }
        let things = match kind.form {
            _ if matches!(node.value, Value::Nothing) => return,
            Form::Own(read) => read(node, found),
            Form::Named {
                article,
                settings,
                read,
            } => named(node, kind.domain, found, |key, node, found| {
                let what = format!("{article} {}", kind.domain);
                let mut known = vec!["name", "icon"];
                known.extend(settings);
                let block = Block::of(node, &what, &known, found)?;
                let (name, icon) = (block.text("name", found), block.icon(found));
                Some(Thing {
                    domain: kind.domain,
                    key: key.to_owned(),
                    object_id: key.to_owned(),
                    name,
                    icon,
                    settings: read(&block, found)?,
                    is_made: false,
                })
            }),
        };
        for (line, thing) in things {
            let place = (found.file.clone(), line);
            if let Some(first) = places.insert(thing.id(), place) {
                let what = "there is one with this name already";
                found.part = Some(format!("{} \"{}\"", thing.domain, thing.key));
                found.tell_of_two(line, what, Some(first));
                found.part = None;
            }
            self.things.push(thing);
        }
    }
}

/// What `read` makes of the entries in `node`, each of which has a name.
/// Returns the line of each.
pub fn named(
    node: &Node,
    domain: &str,
    found: &mut Findings,
    read: impl Fn(&str, &Node, &mut Findings) -> Option<Thing>,
) -> Vec<(usize, Thing)> {
    let Value::Fields(entries) = &node.value else {
        let what = format!("below `{domain}:` belong names, each with a colon");
        found.tell(node.line, what);
        return Vec::new();
    };
    let mut things = Vec::new();
    for entry in entries {
        found.part = Some(format!("{domain} \"{}\"", cut(&entry.name)));
        if !is_key(&entry.name) {
            let what = "a name here has small letters from a to z, digits, and one `_` between \
                        two of them";
            found.tell(entry.line, what);
        }
        let thing = read(&entry.name, &entry.value, found);
        things.extend(thing.map(|thing| (entry.line, thing)));
        found.part = None;
    }
    things
}

/// `cv.slug`
fn is_key(name: &str) -> bool {
    let is_part = |part: &str| {
        let mut bytes = part.bytes();
        !part.is_empty() && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    name.split('_').all(is_part)
}
