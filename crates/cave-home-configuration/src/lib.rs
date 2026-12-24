// SPDX-License-Identifier: Apache-2.0
//! The files in which a household writes what is in its home.
//!
//! They are those of Home Assistant, in the release that `parity.manifest.toml`
//! names: `configuration.yaml` in the folder of the home, with a section for each
//! part of it, and whatever that includes. [`Configuration::read`] gives the
//! sections with everything in its place: `!include` and its four relatives,
//! `!secret`, `!env_var`, blocks that are repeated (`*name`) or taken over (`<<`),
//! and the packages. It does not know what a section is for. Whoever does reads it
//! field by field ([`Node::block`], [`Findings`]), or as a text of its own
//! ([`Node::written`]).
//!
//! # Packages
//!
//! What is about one thing can stand in one place: `packages: !include_dir_named
//! packages` in the section `homeassistant` takes the sections in each file of that
//! folder into those of the home. Then the file `packages/bath.yaml` has the lamp of
//! the bathroom, its timer and its rules, and whoever reads the sections finds them
//! with all others.
//!
//! # A mistake
//!
//! Everything a person has to change is a [`Problem`]: the file, the line in it
//! and a sentence with what to write instead. It belongs to the section in which
//! it stands, and the others are as they would be without it. Only a mistake
//! after which nobody can tell where a section begins, or what is in the packages,
//! is one of the whole file.
//!
//! # Secrets
//!
//! What comes from `secrets.yaml` or from the environment is in no message and
//! in no debug output of this crate. For the words of others there is
//! [`Configuration::without_secrets`].
//!
//! ```
//! use cave_home_configuration::{Configuration, Findings};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let folder = std::env::temp_dir().join(format!("cave-home-{}", std::process::id()));
//! # std::fs::create_dir_all(&folder)?;
//! std::fs::write(folder.join("configuration.yaml"), "homeassistant:\n  nmae: Our home\n")?;
//! # let read = Configuration::read(&folder);
//! # std::fs::remove_dir_all(&folder)?;
//! # let home = read.map_err(|_| "it cannot be read")?.ok_or("it is not there")?;
//! let section = home.sections[0].content.as_ref().map_err(|_| "a mistake")?;
//! let found = Findings::default();
//! if let Some(block) = section.block("the home", &found) {
//!     let name = block.take("name", |node| node.to_text().map(str::to_owned));
//!     assert_eq!(name, None);
//!     block.finish();
//! }
//! let (problems, _) = found.finish();
//! assert_eq!(
//!     problems[0].to_string(),
//!     "configuration.yaml, line 2: `nmae` is not a field of the home; did you mean `name`?"
//! );
//! # Ok(())
//! # }
//! ```

mod files;
mod findings;
mod hiding;
mod include;
mod nearest;
mod node;
mod packages;
mod problem;
mod written;
mod yaml;

pub use files::HomeFile;
pub use findings::{Block, Findings};
pub use nearest::nearest;
pub use node::{Expected, Field, Node, Value};
pub use problem::{Place, Problem};
pub use written::{Secrets, Written, text_of};

use files::{Failure, Files};
use hiding::Hiding;
use packages::{Together, Usual};
use problem::{FileName, shown};
use std::fmt::{self, Debug, Formatter};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The name of the file, the one it has in Home Assistant.
pub const FILE_NAME: &str = "configuration.yaml";

/// What a household has written in [`FILE_NAME`] and the files it includes. The
/// default is one without a section.
#[derive(Clone, Default)]
pub struct Configuration {
    /// In the order of the file, and then those that only the packages have.
    pub sections: Vec<Section>,
    /// Every file that has been read, in this order.
    pub files: Vec<HomeFile>,
    /// What there is to know about the files, and no mistake.
    pub notes: Vec<Problem>,
    hiding: Hiding,
}

/// A part of the home: `automation:` with everything below it.
#[derive(Debug, Clone)]
pub struct Section {
    /// What it is for: `automation`.
    pub name: String,
    /// What a person calls it, if there is more than one for the same:
    /// `morning` in `automation morning:`.
    pub label: Option<String>,
    /// Where its name stands.
    pub place: Place,
    /// What is in it, or everything that a person has to change in it.
    pub content: Result<Node, Vec<Problem>>,
    /// The file, if all of the section is one: `automation: !include
    /// automations.yaml`. It is there as well if that file has a mistake, and
    /// that is then the only one of the section.
    pub file: Option<WholeFile>,
    /// Whether there may be packages in it, also if it has a mistake.
    may_have_packages: bool,
}

/// A file that is a section as a whole.
#[derive(Clone, PartialEq, Eq)]
pub struct WholeFile {
    pub path: PathBuf,
    pub text: String,
    /// Whether the text says everything by itself: it includes no other file,
    /// asks for no secret and takes over no block. Then a reader that knows
    /// what is in it can have the text as it is.
    pub is_plain: bool,
}

impl Configuration {
    /// Reads [`FILE_NAME`] in the `folder` of the home, and every file it
    /// includes. `None` is a home without it.
    ///
    /// # Errors
    /// The file cannot be read, or nobody can tell where its sections begin and
    /// end, or what is in its packages: everything that a person has to change, and
    /// never an empty list.
    pub fn read(folder: &Path) -> Result<Option<Self>, Vec<Problem>> {
        Self::read_with(folder, &[])
    }

    /// The same for a home in which some sections have a file of their own, by their
    /// names: `automation` has its rules in `automations.yaml`, say. If a package
    /// has such a section and [`FILE_NAME`] has none, that file counts with it. In
    /// a home without such a package it is for the caller to read.
    ///
    /// # Errors
    /// Those of [`read`](Self::read).
    pub fn read_with(folder: &Path, usual: &[(&str, &str)]) -> Result<Option<Self>, Vec<Problem>> {
        Self::read_file(folder, FILE_NAME, usual)
    }

    /// The same as [`read`](Self::read) for the file with this `name`, which has the
    /// same form.
    ///
    /// # Errors
    /// Those of [`read`](Self::read).
    pub fn read_as(folder: &Path, name: &str) -> Result<Option<Self>, Vec<Problem>> {
        Self::read_file(folder, name, &[])
    }

    fn read_file(
        folder: &Path,
        name: &str,
        usual: &[(&str, &str)],
    ) -> Result<Option<Self>, Vec<Problem>> {
        let mut files = Files::new(folder);
        let read = match files.home(&folder.join(name)) {
            Ok(read) => read,
            Err(Failure::Missing) => return Ok(None),
            Err(why) => return Err(vec![Problem::new(&place_of(name), why.of_the_home())]),
        };
        if !read.problems.is_empty() {
            return Err(read.problems);
        }
        let of_a_file = |section: &str| {
            let (_, file) = usual.iter().find(|(known, _)| *known == section)?;
            whole_file(&mut files, folder, file)
        };
        let Together { sections, notes } = packages::put_together(read.sections, of_a_file)?;
        let secrets = files.secrets();
        Ok(Some(Self {
            sections,
            notes,
            files: files.opened,
            hiding: Hiding::of(secrets, files.variables),
        }))
    }

    /// The same, and [`without_secrets`](Self::without_secrets) knows those of
    /// `other` as well.
    #[must_use]
    pub fn with_secrets_of(&self, other: &Self) -> Self {
        let mut both = self.clone();
        both.hiding.add(&other.hiding);
        both
    }

    /// `words` without anything that stands in a file with secrets or comes from
    /// the environment: its name is there instead.
    ///
    /// It is for what somebody else says who knows them: a reader that had them
    /// in its text, or a device in the log.
    #[must_use]
    pub fn without_secrets(&self, words: &str) -> String {
        self.hiding.from(words)
    }
}

impl Section {
    /// The section with the name `key`, which can have a label behind it.
    fn new(key: &str, place: Place, content: Result<Node, Vec<Problem>>) -> Self {
        let (name, label) = name_and_label(key);
        Self {
            name: shown(name),
            label: label.map(shown),
            place,
            content,
            file: None,
            may_have_packages: false,
        }
    }

    /// Its name as it stands in the file, with the label behind it if it has one.
    #[must_use]
    pub fn key(&self) -> String {
        let name = self.name.clone();
        self.label
            .as_ref()
            .map_or_else(|| name.clone(), |label| format!("{name} {label}"))
    }

    fn is_called(&self, key: &str) -> bool {
        let (name, label) = name_and_label(key);
        self.name == shown(name) && self.label == label.map(shown)
    }
}

/// What is in the file `name` in the `folder` of the home, `None` if there is none.
fn whole_file(files: &mut Files, folder: &Path, name: &str) -> Usual {
    let content = match files.content(&folder.join(name)) {
        Ok(content) => content,
        Err(Failure::Missing) => return None,
        Err(why) => {
            let place = place_of(name);
            return Some(Err(vec![Problem::new(&place, why.of_the_home())]));
        }
    };
    let node = content.node.clone();
    Some(node.ok_or_else(|| content.problems.clone()))
}

/// The file `name` in the folder of the home, as a whole.
fn place_of(name: &str) -> Place {
    let name = name.to_owned();
    Place {
        file: Arc::new(FileName { name, number: 0 }),
        line: 0,
        column: 0,
    }
}

fn name_and_label(key: &str) -> (&str, Option<&str>) {
    match key.trim().split_once(' ') {
        Some((name, label)) => (name, Some(label)),
        None => (key.trim(), None),
    }
}

impl Debug for Configuration {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Configuration")
            .field("sections", &self.sections)
            .field("files", &self.files)
            .field("notes", &self.notes)
            .finish_non_exhaustive()
    }
}

impl Debug for WholeFile {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("WholeFile")
            .field("path", &self.path)
            .field("is_plain", &self.is_plain)
            .finish_non_exhaustive()
    }
}
