// SPDX-License-Identifier: Apache-2.0
//! What the tags of Home Assistant ask for: `!include` and its four relatives,
//! `!secret` and `!env_var` (<https://www.home-assistant.io/docs/configuration/splitting_configuration/>,
//! <https://www.home-assistant.io/docs/configuration/secrets/>,
//! <https://www.home-assistant.io/docs/configuration/yaml/>, and
//! `annotatedyaml` 1.0.2, `loader.py`).
//!
//! A name is that of a file or folder next to the file in which it stands. Of a
//! folder every file counts that ends in `.yaml`, by name, and then those in the
//! folders in it. Hidden ones and `secrets.yaml` do not.
//!
//! Home Assistant leaves out without a word what does not fit: a list among
//! fields, or a file with another ending in a folder without one that fits.
//! Here that is a mistake, because a person would look for it for a long time.

use crate::WholeFile;
use crate::files::{Failure, SECRETS};
use crate::nearest::nearest;
use crate::node::{Field, Node, Origin, VALUE, Value};
use crate::problem::{Place, did_you_mean, shown};
use crate::yaml::{Builder, Kind, Wrong};
use std::env::{self, VarError};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The tags, and what one of them has behind it.
const TAGS: [(&str, &str); 7] = [
    ("!include", "automations.yaml"),
    ("!include_dir_list", "rooms"),
    ("!include_dir_named", "rooms"),
    ("!include_dir_merge_list", "automations"),
    ("!include_dir_merge_named", "rooms"),
    ("!secret", "wifi"),
    ("!env_var", "TZ"),
];

/// The most entries of a folder that are looked at. A name that is too short by
/// a slip can stand for the whole computer.
const MOST_ENTRIES: usize = 10_000;

/// What the files of a folder are put together to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Together {
    List,
    Named,
    MergedList,
    MergedNamed,
}

/// The files of a folder that count.
#[derive(Default)]
struct Found {
    files: Vec<PathBuf>,
    /// Whether there are others, which have another ending.
    others: bool,
    entries: usize,
}

impl Builder<'_, '_> {
    /// What `tag` asks for with the `text` behind it, `None` for a list or a
    /// block. If that is not to be had, it is told, and there is none.
    pub(crate) fn asked_for(
        &mut self,
        place: &Place,
        tag: &str,
        text: Option<&str>,
    ) -> Option<Node> {
        if self.kind == Kind::Secrets {
            // The secret begins with an exclamation mark.
            self.wrong(place, &Wrong::Character('!'));
            return None;
        }
        if tag == "!input" {
            let what = "`!input` belongs into a blueprint, and those are not possible yet";
            self.tell(place, what);
            return None;
        }
        let Some((tag, example)) = TAGS.iter().find(|(name, _)| *name == tag) else {
            let near = nearest(tag, TAGS.iter().map(|(name, _)| *name));
            // Without a name that is meant it is a text, a password say.
            if near.is_none() {
                self.wrong(place, &Wrong::Character('!'));
                return None;
            }
            let what = format!("`{}` is not known here{}", shown(tag), did_you_mean(near));
            self.tell(place, what);
            return None;
        };
        let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
            let what = format!("`{tag}` needs a name behind it, as in `{tag} {example}`");
            self.tell(place, what);
            return None;
        };
        match *tag {
            "!include" => self.include(place, text),
            "!include_dir_list" => self.folder(place, text, Together::List),
            "!include_dir_named" => self.folder(place, text, Together::Named),
            "!include_dir_merge_list" => self.folder(place, text, Together::MergedList),
            "!include_dir_merge_named" => self.folder(place, text, Together::MergedNamed),
            "!secret" => self.secret(place, text),
            _ => self.variable(place, text),
        }
    }

    /// The file or folder that somebody calls `name` in this file.
    fn beside(&self, name: &str) -> PathBuf {
        let folder = self.path.parent();
        folder.map_or_else(|| PathBuf::from(name), |folder| folder.join(name))
    }

    fn include(&mut self, place: &Place, name: &str) -> Option<Node> {
        let path = self.beside(name);
        let content = match self.files.content(&path) {
            Ok(content) => content,
            Err(why) => {
                let what = match why {
                    Failure::Missing => {
                        let near = like(name, &path, Path::is_file);
                        format!("{}{}", why.of(name), did_you_mean(near.as_deref()))
                    }
                    Failure::Folder => format!(
                        "`{}` is a folder; `!include` takes a file, and `!include_dir_merge_list` \
                         the lists in the files of a folder",
                        shown(name)
                    ),
                    why => why.of(&self.files.name_of(&path)),
                };
                self.tell(place, what);
                return None;
            }
        };
        if self.is_a_section() {
            self.whole = Some(WholeFile {
                path,
                text: content.text.clone(),
                is_plain: content.is_plain,
            });
        }
        self.tell_all(&content.problems);
        content.node.clone()
    }

    fn folder(&mut self, place: &Place, name: &str, together: Together) -> Option<Node> {
        let path = self.beside(name);
        let found = match files_in(&path) {
            Ok(Some(found)) => found,
            Ok(None) => {
                let what = format!(
                    "the folder `{}` has too much in it to look at all of it",
                    shown(name)
                );
                self.tell(place, what);
                return None;
            }
            Err(error) => {
                let what = match error.kind() {
                    ErrorKind::NotFound | ErrorKind::NotADirectory => {
                        let near = like(name, &path, Path::is_dir);
                        let near = did_you_mean(near.as_deref());
                        format!("there is no folder `{}`{near}", shown(name))
                    }
                    ErrorKind::PermissionDenied => format!(
                        "the folder `{}`, or one in it, is closed to the user your home runs as",
                        shown(name)
                    ),
                    _ => format!("the folder `{}` cannot be read ({error})", shown(name)),
                };
                self.tell(place, what);
                return None;
            }
        };
        if found.files.is_empty() && found.others {
            let what = format!(
                "no file in the folder `{}` ends in `.yaml`, and others are not read",
                shown(name)
            );
            self.tell(place, what);
            return None;
        }
        let (mut items, mut fields) = (Vec::new(), Vec::new());
        for path in found.files {
            let content = match self.files.content(&path) {
                Ok(content) => content,
                Err(why) => {
                    let what = why.of(&self.files.name_of(&path));
                    self.tell(place, what);
                    continue;
                }
            };
            self.tell_all(&content.problems);
            let Some(node) = content.node.clone() else {
                continue;
            };
            match (together, node.value) {
                (Together::Named, value) => {
                    let name = path.file_stem().and_then(OsStr::to_str).unwrap_or_default();
                    let field = Field {
                        name: name.to_owned(),
                        place: node.place.clone(),
                        value: Node { value, ..node },
                    };
                    put(&mut fields, field);
                }
                (_, Value::Nothing) => {}
                (Together::List, value) => items.push(Node { value, ..node }),
                // A part of a secret has no name by which the home could ask for
                // it again.
                (Together::MergedList, Value::List(more)) if node.origin.is_none() => {
                    items.extend(more);
                }
                (Together::MergedNamed, Value::Fields(more)) if node.origin.is_none() => {
                    for field in more {
                        put(&mut fields, field);
                    }
                }
                (Together::MergedList, _) => {
                    let what = "this file has to be a list, and everything in it starts with a \
                                dash, because `!include_dir_merge_list` puts lists together";
                    self.tell(&node.place, what);
                }
                (Together::MergedNamed, _) => {
                    let what = "this file has to have fields with a name and a colon, because \
                                `!include_dir_merge_named` puts those together";
                    self.tell(&node.place, what);
                }
            }
        }
        let is_a_list = matches!(together, Together::List | Together::MergedList);
        let of_fields = fields.iter().map(|field| &field.value);
        let (size, depth) = items.iter().chain(of_fields).fold((VALUE, 0), |all, node| {
            (all.0 + node.size, all.1.max(node.depth))
        });
        Some(Node {
            place: place.clone(),
            value: if is_a_list {
                Value::List(items)
            } else {
                Value::Fields(fields)
            },
            origin: None,
            size,
            depth: depth + 1,
        })
    }

    fn secret(&mut self, place: &Place, name: &str) -> Option<Node> {
        let found = self.files.secret(self.path, place, name);
        found.map_err(|problems| self.tell_all(&problems)).ok()
    }

    /// The name of a variable, and perhaps what counts without it.
    fn variable(&mut self, place: &Place, text: &str) -> Option<Node> {
        let mut words = text.split_whitespace();
        let name = words.next().unwrap_or_default();
        let default: Vec<&str> = words.collect();
        let value = match env::var(name) {
            Ok(value) => {
                let variable = (name.to_owned(), value.clone());
                self.files.variables.push(variable);
                value
            }
            Err(VarError::NotPresent) if !default.is_empty() => default.join(" "),
            Err(VarError::NotPresent) => {
                let what = format!("there is no environment variable `{}`", shown(name));
                self.tell(place, what);
                return None;
            }
            Err(VarError::NotUnicode(_)) => {
                let what = format!(
                    "what is in the environment variable `{}` is no text in UTF-8",
                    shown(name)
                );
                self.tell(place, what);
                return None;
            }
        };
        let value = Value::Text {
            text: value,
            plain: false,
        };
        let origin = Arc::new(Origin::Variable(text.to_owned()));
        Some(Node::new(place.clone(), value).hidden(place, &origin))
    }
}

/// Puts `field` among `fields`, in the place of the one with its name.
fn put(fields: &mut Vec<Field>, field: Field) {
    match fields.iter_mut().find(|earlier| earlier.name == field.name) {
        Some(earlier) => *earlier = field,
        None => fields.push(field),
    }
}

/// The files that count in `folder`, or `None` if there is too much in it.
fn files_in(folder: &Path) -> io::Result<Option<Found>> {
    let mut found = Found::default();
    // The folder to look into next is the last one.
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&folder)? {
            found.entries += 1;
            if found.entries > MOST_ENTRIES {
                return Ok(None);
            }
            let entry = entry?;
            if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                entries.push((entry.path(), entry.file_type()?.is_dir()));
            }
        }
        entries.sort_by(|one, other| other.cmp(one));
        for (path, is_folder) in entries.iter().rev() {
            if *is_folder || path.file_name() == Some(OsStr::new(SECRETS)) || !path.is_file() {
                continue;
            }
            if path.extension() == Some(OsStr::new("yaml")) {
                found.files.push(path.clone());
            } else {
                found.others = true;
            }
        }
        let below = entries.into_iter().filter(|(_, is_folder)| *is_folder);
        folders.extend(below.map(|(path, _)| path));
    }
    Ok(Some(found))
}

/// The name that was meant by `name`, which leads to `path`, where there is
/// nothing: one next to it that is what it has to be.
fn like(name: &str, path: &Path, is_right: impl Fn(&Path) -> bool) -> Option<String> {
    let entries = fs::read_dir(path.parent()?).ok()?;
    let mut names = Vec::new();
    for entry in entries.take(MOST_ENTRIES).flatten() {
        if is_right(&entry.path()) {
            names.extend(entry.file_name().into_string());
        }
    }
    names.sort();
    let near = nearest(
        path.file_name()?.to_str()?,
        names.iter().map(String::as_str),
    )?;
    let near = Path::new(name).with_file_name(near);
    Some(near.display().to_string())
}
