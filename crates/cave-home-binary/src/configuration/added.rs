// SPDX-License-Identifier: Apache-2.0
//! `added-devices.yaml`: the devices that somebody has added on the page of the
//! home. `configuration.yaml` belongs to the household, and the home only reads
//! that (ADR-045), so these have a file of their own, with the same sections.
//!
//! A person can move a line of it into `configuration.yaml`, or take it out. The
//! same device in both files is the one that is written by hand. A mistake in one of
//! them leaves the other as it is.
//!
//! It can only have sections for devices. What a home does, and who may come in,
//! stands in the file of the household.

use super::{Made, Section, made_with};
use crate::kept;
use cave_home_configuration::{Configuration, FILE_NAME as BY_HAND, Node, Problem, Value};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;

/// The name of the file, in the data folder.
pub const FILE_NAME: &str = "added-devices.yaml";

/// The sections that count in it.
const DEVICES: [&str; 1] = ["wled"];

/// What a new file begins with.
const ABOUT: &str = "\
# The devices that somebody has added on the page of your home, a line for each.
# You can take a line out, or move it into configuration.yaml: what stands there
# counts. Your home reads both files when it starts.
";

/// What stands in the file, and what there is to say about it.
#[derive(Default)]
pub struct Added {
    pub all: Arc<Configuration>,
    pub said: Vec<Problem>,
    /// Whether nobody can tell what stands in it.
    pub is_lost: bool,
}

impl Added {
    pub fn read(folder: &Path) -> Self {
        match Configuration::read_as(folder, FILE_NAME) {
            Ok(all) => {
                let all = Arc::new(all.unwrap_or_default());
                let others = all.sections.iter().filter(|one| !is_for_devices(&one.name));
                let said = others.map(|one| {
                    let what = format!(
                        "`{}` does not count in this file; write it into {BY_HAND}",
                        one.name
                    );
                    Problem::new(&one.place, what)
                });
                Self {
                    said: said.collect(),
                    all,
                    is_lost: false,
                }
            }
            Err(said) => Self {
                said,
                is_lost: true,
                ..Self::default()
            },
        }
    }

    /// The names of the devices in it that count beside those in `by_hand`, as they
    /// stand there.
    pub fn names_beside(&self, by_hand: &Configuration) -> Vec<String> {
        let beside = |name: &'static &'static str| self.beside(by_hand, name, &mut Vec::new());
        let counting = DEVICES.iter().flat_map(beside);
        counting.map(|(key, _)| key).collect()
    }

    /// The sections `name` that count beside those in `by_hand`. What there is to
    /// know about the others is `said`.
    pub fn beside(
        &self,
        by_hand: &Configuration,
        name: &str,
        said: &mut Vec<Problem>,
    ) -> Vec<(String, Node)> {
        let mut counting = Vec::new();
        if !is_for_devices(name) {
            return counting;
        }
        let same = |one: &&cave_home_configuration::Section| one.name == name;
        for section in self.all.sections.iter().filter(same) {
            let addresses = section.content.as_ref().map(addresses);
            let addresses = addresses.unwrap_or_default();
            let mut theirs = by_hand.sections.iter().filter(same);
            let twin = theirs.find(|theirs| {
                let content = theirs.content.as_ref();
                let known = content.map(self::addresses).unwrap_or_default();
                theirs.key() == section.key() || known.iter().any(|one| addresses.contains(one))
            });
            match (twin, &section.content) {
                (Some(twin), _) => {
                    let what = format!(
                        "this device stands in {} as well, and what you have written there counts",
                        twin.place
                    );
                    said.push(Problem::new(&section.place, what));
                }
                (None, Ok(node)) => counting.push((section.key(), node.clone())),
                (None, Err(problems)) => said.extend(problems.iter().cloned()),
            }
        }
        counting
    }
}

fn is_for_devices(name: &str) -> bool {
    DEVICES.contains(&name)
}

/// Where the devices in `node` are: each is an address, or has one as its `host`.
fn addresses(node: &Node) -> Vec<String> {
    let of_one = |one: &Node| {
        let host = one.field("host").unwrap_or(one);
        let text = host.to_text().ok()?.trim().to_lowercase();
        let text = text.strip_prefix("http://").unwrap_or(&text);
        let text = text.trim_end_matches('/');
        Some(text.strip_suffix(":80").unwrap_or(text).to_owned())
    };
    node.items().iter().filter_map(of_one).collect()
}

/// What `read` makes of sections that were `added`, without any others.
pub fn alone<T>(
    name: &str,
    added: &[(String, Node)],
    read: impl Fn(&Section<'_>) -> Option<T>,
) -> Option<Made<T>> {
    made_with(&Arc::default(), name, added, read)
}

/// Writes the device in `line` at the end of the file in `folder`.
///
/// A line is `wled shelf: 192.0.2.32`, say. It takes the place of one with the same
/// name. Everything else in the file stays as it is, and only its owner can read it.
///
/// # Errors
/// The file cannot be written, or has a mistake in it, or `line` is not a device.
/// Nothing has changed then.
pub fn add(folder: &Path, line: &str) -> io::Result<()> {
    let refused = |what: String| io::Error::new(ErrorKind::InvalidData, what);
    let read = |text: &str| {
        Configuration::of_text(folder, FILE_NAME, text).map_err(|problems| {
            let first = problems.first().map(ToString::to_string);
            refused(first.unwrap_or_default())
        })
    };
    let no_device = || refused("this is not the line of one device".to_owned());
    let device = read(line)?;
    let [device] = device.sections.as_slice() else {
        return Err(no_device());
    };
    let has_something = |node: &Node| !matches!(node.value, Value::Nothing);
    let is_whole = device.content.as_ref().is_ok_and(has_something);
    if line.contains(char::is_control) || !is_for_devices(&device.name) || !is_whole {
        return Err(no_device());
    }
    let text = match fs::read_to_string(folder.join(FILE_NAME)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => ABOUT.to_owned(),
        Err(error) => return Err(error),
    };
    let before = read(&text)?;
    let same = |one: &&cave_home_configuration::Section| one.key() == device.key();
    let old = before.sections.iter().find(same);
    let old = old.map(|old| old.place.line());
    let lines = (1..).zip(text.lines());
    let mut new = String::new();
    for (_, kept) in lines.filter(|(number, _)| Some(*number) != old) {
        new.push_str(kept);
        new.push('\n');
    }
    new.push_str(line);
    new.push('\n');
    // Somebody may have given the old one more lines than one.
    let count = before.sections.len() + usize::from(old.is_none());
    if read(&new)?.sections.len() != count {
        return Err(refused(format!(
            "`{}` stands in {FILE_NAME} already, in several lines",
            device.key()
        )));
    }
    kept::keep(folder, FILE_NAME, &new)
}

#[cfg(test)]
mod tests;
