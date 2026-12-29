// SPDX-License-Identifier: Apache-2.0
//! What a household has written in `configuration.yaml`, for the parts of its
//! home.
//!
//! The file and those it includes are read by [`cave_home_configuration`], once
//! at every start. Each part of the home reads its own sections with
//! [`Reading::section`]: that is where the place of the home, the rules and the
//! settings of every adapter come from ([`crate::adapters`]). A home without the
//! file is one without settings: devices with Tasmota, `automations.yaml` and a
//! Hue bridge that somebody has paired need none.
//!
//! # A mistake in the file
//!
//! It never stops the home, and it takes nothing away that worked before. The
//! log says everything a person has to change, one line for each, and until then
//!
//! - a section with a mistake is as it was when it was last all right. Half of a
//!   KNX installation, or a zone that is gone, would be a home nobody has asked
//!   for: rules would name devices that are not there. Every other section is as
//!   it stands in the file;
//! - without anything from before, the home starts without that section. In
//!   `homeassistant` the fields that are right count then: they have nothing to
//!   do with one another;
//! - a file in which nobody can tell where a section begins is as a whole what it
//!   was before.
//!
//! For that the home keeps a copy of the sections that were all right in
//! [`COPY_NAME`], for its owner only. It has the names of the secrets in it and
//! not the secrets. Rules that stand in a file of their own have a copy of their
//! own ([`crate::automations`]).
//!
//! What the home does not know, it says, and goes on: somebody who moves from
//! Home Assistant sees what is still to come. A name that looks like one it knows
//! is a mistake.

mod added;
mod devices;
mod home;
mod page;

pub use added::add;
pub use devices::{DeviceSettings, Unencrypted};
pub use home::HomeSettings;
pub use page::PageSettings;

use crate::automations::{self, Before, Rules, Source, by_hand, typed};
use crate::config::ConfigLayer;
use crate::kept;
use added::Added;
use cave_home_configuration::{
    Configuration, FILE_NAME, Findings, HomeFile, Node, Place, Problem, Secrets, Value, Written,
    text_of,
};
use cave_home_hub::Clock;
use cave_home_tls::Pair;
use std::cell::OnceCell;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// The name of the copy of the sections that were all right, in the data folder.
pub const COPY_NAME: &str = "configuration.last-good.yaml";

/// The section about the home as a whole. Its fields have nothing to do with one
/// another, so those that are right count also if there is one that is not.
const HOME: &str = "homeassistant";

/// The section with the rules.
const RULES: &str = "automation";

/// What the copy begins with.
const ABOUT_THE_COPY: &str = "\
# Your home has made this file from the sections of configuration.yaml that were
# all right at its last start. It goes back to them when there is a mistake in
# that file. What you change here does nothing.
";

/// A section that every file for Home Assistant has, and that says nothing.
const SAYS_NOTHING: &str = "default_config";

/// Sections that only hold what stands in them. An empty one, as Home Assistant
/// makes some of them for everybody, is no news.
const HOLDERS: [&str; 20] = [
    "alarm_control_panel",
    "binary_sensor",
    "climate",
    "counter",
    "cover",
    "fan",
    "group",
    "input_boolean",
    "input_button",
    "input_datetime",
    "input_number",
    "input_select",
    "input_text",
    "light",
    "scene",
    "schedule",
    "script",
    "sensor",
    "switch",
    "timer",
];

/// Sections of parts that this home has and that need none, and what to do
/// instead.
const ELSEWHERE: [(&str, &str); 5] = [
    (
        "hue",
        "a Hue bridge needs nothing here: `cave-home hue pair` makes it a part of your home",
    ),
    (
        "notify",
        "what your home writes to the phones stands in a file of its own, `notifications.yaml`, \
         and not in `notify`",
    ),
    (
        "tasmota",
        "devices with Tasmota need nothing here: they are in your home as soon as they connect \
         to it",
    ),
    (
        "ssdp",
        "your home looks for devices by itself: what there is to say about that stands in `finder`",
    ),
    (
        "zeroconf",
        "your home looks for devices by itself: what there is to say about that stands in `finder`",
    ),
];

/// Where that stands which people look for in the section `name`.
#[must_use]
pub fn elsewhere(name: &str) -> Option<&'static str> {
    let found = ELSEWHERE.iter().find(|(known, _)| *known == name);
    found.map(|(_, instead)| *instead)
}

/// The file of a home while its parts read their sections.
pub struct Reading {
    folder: PathBuf,
    /// The sections that count: those of the file, or those from before if
    /// nobody can read that.
    now: Arc<Configuration>,
    state: State,
    /// The devices that somebody has added on the page.
    added: Added,
    /// The sections from before, once somebody has asked for them.
    before: OnceCell<Option<Arc<Configuration>>>,
    /// Everything there is to say, with its place.
    said: Vec<Problem>,
    of_other_files: Vec<String>,
    /// The names of the sections that somebody reads.
    known: Vec<&'static str>,
    /// The names of those with a mistake, and where they stand: these are as
    /// before, the next ones are left out, and of the last ones only what is
    /// wrong.
    as_before: Vec<(Place, String)>,
    left_out: Vec<(Place, String)>,
    partly: Vec<(Place, String)>,
    /// Files with settings of their own that cannot be used.
    other_files: Vec<String>,
    /// The sections that are all right, for the copy.
    good: Vec<(String, Node)>,
    /// What stands in the section about the devices, once somebody has read it.
    devices: Option<DeviceSettings>,
}

/// How it is with the file as a whole.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// There is none.
    None,
    Read,
    /// It cannot be read, and what the home had before counts.
    Before,
    /// It cannot be read, and there is nothing from before.
    Lost,
}

/// A section, for whoever knows what it is about.
pub struct Section<'r> {
    /// What is in it: one node, or several if it stands there several times with
    /// different words behind its name.
    pub nodes: Vec<&'r Node>,
    /// Where to say what is wrong and what there is to know.
    pub found: &'r Findings,
    all: &'r Arc<Configuration>,
}

/// What somebody has made of a section.
struct Made<T> {
    /// Where it stands.
    place: Place,
    value: Option<T>,
    problems: Vec<Problem>,
    notes: Vec<Problem>,
    nodes: Vec<(String, Node)>,
}

impl Reading {
    /// Reads the file in `folder`.
    #[must_use]
    pub fn of(folder: &Path) -> Self {
        let mut reading = Self {
            folder: folder.to_owned(),
            now: Arc::default(),
            added: Added::read(folder),
            state: State::None,
            before: OnceCell::new(),
            said: Vec::new(),
            of_other_files: Vec::new(),
            known: Vec::new(),
            as_before: Vec::new(),
            left_out: Vec::new(),
            partly: Vec::new(),
            other_files: Vec::new(),
            good: Vec::new(),
            devices: None,
        };
        match Configuration::read(folder) {
            Ok(None) => {}
            Ok(Some(now)) => {
                reading.state = State::Read;
                reading.now = Arc::new(now);
            }
            Err(problems) => {
                reading.said = problems;
                reading.state = State::Lost;
                if let Some(before) = reading.earlier() {
                    reading.state = State::Before;
                    reading.now = before;
                }
            }
        }
        // They can have secrets as well.
        reading.now = Arc::new(reading.now.with_secrets_of(&reading.added.all));
        reading
    }

    /// The data folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Whether the home reads its rules from the file at `path`, as far as that
    /// is the one in which rules stand unless somebody says something else.
    #[must_use]
    pub fn has_its_rules_in(&self, path: &Path) -> bool {
        let is_the_usual_one = self.folder.join(automations::FILE_NAME) == path;
        let says_where = self.now.sections.iter().any(|one| one.name == RULES);
        let is_read = self.now.files.iter().any(|file| file.path == path);
        !is_the_usual_one || !says_where || is_read
    }

    /// What `read` makes of the section `name`, `None` if there is none.
    ///
    /// If it finds something wrong there, it reads what stood there when it was
    /// last all right. Without that the home starts without the section, except
    /// for [`HOME`].
    pub fn section<T>(
        &mut self,
        name: &'static str,
        read: impl Fn(&Section<'_>) -> Option<T>,
    ) -> Option<T> {
        self.known.push(name);
        let now = self.now.clone();
        let added = self.added_beside(&now, name, &read);
        let mut made = made_with(&now, name, &added, &read)?;
        if !made.problems.is_empty() && !added.is_empty() {
            // Without them there may be nothing wrong.
            let (place, key) = (added[0].1.place.clone(), added[0].0.clone());
            match made_of(&now, name, &read) {
                Some(by_hand) if by_hand.problems.is_empty() => {
                    self.said.append(&mut made.problems);
                    self.left_out.push((place, key));
                    made = by_hand;
                }
                Some(by_hand) => made = by_hand,
                None => {}
            }
        }
        self.said.append(&mut made.notes);
        if made.problems.is_empty() {
            self.good.append(&mut made.nodes);
            return made.value;
        }
        self.said.append(&mut made.problems);
        let before = self.earlier();
        let before = before.and_then(|before| {
            // What there is to know about them was said already.
            let added = self.added.beside(&before, name, &mut Vec::new());
            let both = made_with(&before, name, &added, &read);
            let both = both.filter(|both| both.problems.is_empty());
            both.or_else(|| made_of(&before, name, &read))
        });
        if let Some(mut before) = before.filter(|before| before.problems.is_empty()) {
            self.good.append(&mut before.nodes);
            self.as_before.push((made.place, name.to_owned()));
            return before.value;
        }
        let counts_in_part = name == HOME && made.value.is_some();
        let names = if counts_in_part {
            &mut self.partly
        } else {
            &mut self.left_out
        };
        names.push((made.place, name.to_owned()));
        if counts_in_part {
            return made.value;
        }
        let of_the_page = added::alone(name, &added, &read)?;
        of_the_page.value
    }

    /// The devices of the section `name` that were added on the page and count beside
    /// those in `by_hand`. What is wrong with them is told, and then none of them
    /// counts.
    fn added_beside<T>(
        &mut self,
        by_hand: &Configuration,
        name: &'static str,
        read: impl Fn(&Section<'_>) -> Option<T>,
    ) -> Vec<(String, Node)> {
        let added = self.added.beside(by_hand, name, &mut self.said);
        let made = added::alone(name, &added, read);
        if let Some(mut made) = made.filter(|made| !made.problems.is_empty()) {
            self.said.append(&mut made.problems);
            let added = added.into_iter();
            self.left_out
                .extend(added.map(|(key, node)| (node.place, key)));
            return Vec::new();
        }
        added
    }

    /// Whether the field `field` of the section `name` says yes, by the file as it is
    /// now: what somebody has said there before does not count.
    #[must_use]
    pub fn says_yes(&self, name: &str, field: &str) -> bool {
        let is_yes = |section: &cave_home_configuration::Section| {
            let content = section.content.as_ref().ok();
            let answer = content.and_then(|node| node.field(field)?.to_bool().ok());
            answer == Some(true)
        };
        let mut sections = self.now.sections.iter().filter(|one| one.name == name);
        self.has(name) && sections.all(is_yes)
    }

    /// Whether there is a section `name` in the file as it is now.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.now.sections.iter().any(|one| one.name == name)
    }

    /// The home goes without the section `name`, for the reason in `why`, and also
    /// if it had one before.
    pub fn without(&mut self, name: &'static str, why: &str) {
        self.known.push(name);
        for section in self.now.sections.iter().filter(|one| one.name == name) {
            match &section.content {
                Ok(node) => {
                    self.said.push(Problem::new(&section.place, why));
                    self.good.push((section.key(), node.clone()));
                }
                Err(problems) => {
                    self.said.extend(problems.iter().cloned());
                    self.left_out.push((section.place.clone(), section.key()));
                }
            }
        }
    }

    /// Whether the home has nothing of the section `name` because of a mistake, and
    /// not because nobody has written one.
    #[must_use]
    pub fn is_in_doubt(&self, name: &str) -> bool {
        let is_left_out = |(_, left_out): &(Place, String)| left_out == name;
        matches!(self.state, State::Before | State::Lost) || self.left_out.iter().any(is_left_out)
    }

    /// Whether there is a section whose name is nearly `name`: a slip, perhaps.
    #[must_use]
    pub fn has_nearly(&self, name: &str) -> bool {
        let is_near = |section: &str| {
            section != name && cave_home_configuration::nearest(section, [name]).is_some()
        };
        let mut sections = self.now.sections.iter();
        sections.any(|section| is_near(&section.name))
    }

    /// What stands in the sections `name`, and what stood there before: one of the
    /// two will count, and nobody has read them yet.
    #[must_use]
    pub fn whatever_counts(&self, name: &str) -> Vec<Node> {
        let both = [Some(self.now.clone()), self.earlier()];
        let sections = both.iter().flatten().flat_map(|one| &one.sections);
        let sections = sections.filter(|section| section.name == name);
        let nodes = sections.filter_map(|section| section.content.clone().ok());
        nodes.collect()
    }

    /// Whether the section `name` counts as it was before, because of a mistake in
    /// what stands there now.
    #[must_use]
    pub fn is_as_before(&self, name: &str) -> bool {
        self.as_before.iter().any(|(_, known)| known == name)
    }

    /// Whether there is a section whose name looks like a slip in `name`. Nobody
    /// reads what stands there, so it counts as one that cannot be read.
    #[must_use]
    pub fn is_misspelt(&self, name: &str) -> bool {
        let is_near = |other: &str| cave_home_configuration::nearest(other, [name]).is_some();
        let mut others = self.now.sections.iter().filter(|other| other.name != name);
        // A space in the middle makes two words of it.
        others.any(|other| is_near(&other.name) || is_near(&other.key()))
    }

    /// Whether something stands in the wrong place that looks like a part of the
    /// section `name`, which has these `fields`: one of them stands at the left
    /// margin, or all of the section stands in another one. Nobody reads what stands
    /// there, and that is told.
    pub fn is_misplaced(&mut self, name: &'static str, fields: &[&'static str]) -> bool {
        let now = self.now.clone();
        let mut is_so = false;
        for section in &now.sections {
            let field = fields.iter().find(|field| **field == section.name);
            let inside = section.content.as_ref().ok();
            let (place, what) = if let Some(field) = field {
                self.known.push(field);
                let what = format!(
                    "`{field}` belongs into the section `{name}`; put two spaces in front of it, and \
                     in front of every line below it that belongs to it"
                );
                (&section.place, what)
            } else if let Some(node) = inside.and_then(|node| node.field(name)) {
                let what = format!(
                    "`{name}` is a section of its own; it begins at the left margin, without a space \
                     in front of it"
                );
                (&node.place, what)
            } else {
                continue;
            };
            self.said.push(Problem::new(place, what));
            self.partly.push((place.clone(), name.to_owned()));
            is_so = true;
        }
        is_so
    }

    /// What `read` makes of the section `name` as it stands in the file now, for a
    /// person who asks for something: how it was before does not matter then. `None`
    /// if there is no such section.
    ///
    /// # Errors
    /// What is wrong with it or with the file, a line for each thing.
    pub fn section_now<T>(
        &self,
        name: &str,
        read: impl Fn(&Section<'_>) -> Option<T>,
    ) -> Result<Option<T>, String> {
        let made = match self.state {
            State::None => None,
            State::Read => made_of(&self.now, name, read),
            State::Before | State::Lost => return Err(self.told(&self.said)),
        };
        let Some(made) = made else { return Ok(None) };
        if made.problems.is_empty() {
            Ok(made.value)
        } else {
            Err(self.told(&made.problems))
        }
    }

    /// The lines about these problems, without secrets.
    fn told(&self, problems: &[Problem]) -> String {
        let lines = problems.iter().map(ToString::to_string);
        let lines = lines.map(|line| self.now.without_secrets(&line));
        lines.collect::<Vec<_>>().join("\n")
    }

    /// A `file` with settings of its own cannot be used, and that is told, a line
    /// for each thing.
    pub fn other_file(&mut self, file: &str, told: &str) {
        self.of_other_files.extend(told.lines().map(str::to_owned));
        self.other_files.push(file.to_owned());
    }

    /// The sections from before, if they can be used and do not count already.
    fn earlier(&self) -> Option<Arc<Configuration>> {
        if self.state == State::Before {
            return None;
        }
        let before = self.before.get_or_init(|| {
            let found = Configuration::read_as(&self.folder, COPY_NAME);
            found.ok().flatten().map(Arc::new)
        });
        before.clone()
    }

    /// Where the rules of the home stand.
    fn rules(&mut self) -> Rules {
        self.known.push(RULES);
        let before = self.earlier().and_then(|before| {
            let of_a_file = rules_in_a_file(&before, &self.folder);
            let (text, nodes) = if let Some(Source::File { nodes, .. }) = of_a_file {
                (None, nodes)
            } else {
                let made = made_of(&before, RULES, as_text)?;
                (Some(made.value?), made.nodes)
            };
            let copy = self.folder.join(COPY_NAME);
            Some(Before { copy, text, nodes })
        });
        if let Some(source) = rules_in_a_file(&self.now, &self.folder) {
            return Rules { source, before };
        }
        let Some(mut made) = made_of(&self.now, RULES, as_text) else {
            let own_file = Rules::in_own_file(&self.folder);
            return Rules { before, ..own_file };
        };
        self.said.append(&mut made.problems);
        let read = match self.state {
            State::Before => COPY_NAME,
            _ => FILE_NAME,
        };
        let source = Source::Sections {
            path: self.folder.join(read),
            to_correct: self.folder.join(FILE_NAME),
            what_to_do: self.what_to_do(),
            now: made.value,
            nodes: made.nodes,
        };
        Rules { source, before }
    }

    /// Everything has been read that somebody knows.
    #[must_use]
    pub fn finish(mut self) -> Settings {
        let rules = self.rules();
        self.tell_the_others();
        self.said.append(&mut self.added.said);
        // First those of the household.
        let is_added = |told: &Problem| told.place().file() == added::FILE_NAME;
        self.said.sort_by(|one, other| {
            let place = |told| (is_added(told), told.place());
            place(one).cmp(&place(other))
        });
        let said = std::mem::take(&mut self.said);
        let now = self.now.clone();
        let said = said
            .iter()
            .map(|told| now.without_secrets(&told.to_string()));
        let mut about: Vec<String> = Vec::new();
        for line in said {
            if !about.contains(&line) {
                about.push(line);
            }
        }
        about.append(&mut self.of_other_files);
        about.extend(self.what_was_added());
        about.extend(self.open_to_others(&rules));
        about.extend(self.not_read());
        let lost = self.added.is_lost.then(|| added::FILE_NAME.to_owned());
        let lost = Vec::from_iter(lost);
        Settings {
            path: self.folder.join(FILE_NAME),
            copy: self.folder.join(COPY_NAME),
            what_to_do: self.what_to_do(),
            state: self.state,
            about,
            as_before: in_order(self.as_before),
            left_out: [in_order(self.left_out), lost, self.other_files].concat(),
            partly: in_order(self.partly),
            good: self.good,
            rules,
            // What counts from before has secrets as well.
            hiding: match self.before.into_inner().flatten() {
                Some(before) => Arc::new(self.now.with_secrets_of(&before)),
                None => self.now,
            },
        }
    }

    /// The sections that nobody has read.
    fn tell_the_others(&mut self) {
        let others = ELSEWHERE.iter().map(|(name, _)| *name);
        let known: Vec<&str> = self.known.iter().copied().chain(others).collect();
        for section in &self.now.sections {
            let name = section.name.as_str();
            if self.known.contains(&name) || name == SAYS_NOTHING {
                continue;
            }
            // Its name itself is wrong.
            let of_its_name = |told: &&Problem| told.place() == &section.place;
            let problems = section.content.as_ref().err().into_iter().flatten();
            let mut problems = problems.filter(of_its_name).peekable();
            if problems.peek().is_some() {
                self.said.extend(problems.cloned());
                self.left_out.push((section.place.clone(), section.key()));
                continue;
            }
            let mut tell = |what: String| self.said.push(Problem::new(&section.place, what));
            if let Some(instead) = elsewhere(name) {
                tell(instead.to_owned());
                continue;
            }
            if let Some(near) = cave_home_configuration::nearest(name, known.iter().copied()) {
                tell(format!(
                    "there is no section `{name}`; did you mean `{near}`?"
                ));
                self.left_out.push((section.place.clone(), section.key()));
                continue;
            }
            let is_empty = section
                .content
                .as_ref()
                .is_ok_and(|node| match &node.value {
                    Value::Nothing => true,
                    Value::List(items) => items.is_empty(),
                    Value::Fields(fields) => fields.is_empty(),
                    Value::Text { .. } => false,
                });
            if !(is_empty && HOLDERS.contains(&name)) {
                tell(format!("your home does nothing with `{name}` yet"));
            }
        }
    }

    /// Which devices come from the page, and not from the file of the household.
    fn what_was_added(&self) -> Option<String> {
        let names = self.added.names_beside(&self.now);
        (!names.is_empty()).then(|| {
            format!(
                "{} has {}, added on the page of your home",
                added::FILE_NAME,
                all_of(&names)
            )
        })
    }

    /// The files in which somebody else can have the home do something, or in
    /// which they can read a secret.
    fn open_to_others(&self, rules: &Rules) -> Vec<String> {
        let mut files = [&*self.now.files, &*self.added.all.files].concat();
        if let Source::File { name, path, .. } = &rules.source {
            if !files.iter().any(|file| file.path == *path) {
                files.extend(HomeFile::look(name, path));
            }
        }
        let mut lines = Vec::new();
        for file in files {
            let (name, path) = (&file.name, typed(&file.path));
            if file.others_can_change {
                let folder = file.path.parent().map(typed).unwrap_or_default();
                lines.push(format!(
                    "{name} can be changed by other users of this computer, and your home does \
                     what stands in it — `sudo chmod go-w {folder} {path}` ends that"
                ));
            }
            let is_secret = file.path.file_name() == Some("secrets.yaml".as_ref());
            if is_secret && file.others_can_read {
                lines.push(format!(
                    "{name} can be read by other users of this computer — `sudo chmod go-rwx \
                     {path}` ends that; somebody may know what is in it"
                ));
            }
        }
        lines
    }

    /// Whoever has had rules before looks for them in the file they are in.
    fn not_read(&self) -> Option<String> {
        let own_file = self.folder.join(automations::FILE_NAME);
        (!self.has_its_rules_in(&own_file) && own_file.is_file()).then(|| {
            format!(
                "{} is not read, because `{RULES}` in {FILE_NAME} says which rules your home \
                 follows",
                own_file.display()
            )
        })
    }

    /// What a person does who has read what is wrong.
    fn what_to_do(&self) -> String {
        format!(
            "correct it, check it with {}, and start your home again",
            by_hand(&check_of(&self.folder))
        )
    }
}

/// The command that looks for mistakes in the settings in `folder`.
fn check_of(folder: &Path) -> String {
    let usual = ConfigLayer::defaults().data_dir;
    let command = "cave-home check-config";
    if usual.is_some_and(|usual| Path::new(&usual) == folder) {
        command.to_owned()
    } else {
        format!("{command} --data-dir {}", typed(folder))
    }
}

/// What `read` makes of the sections with this `name`, `None` if there are none.
fn made_of<T>(
    configuration: &Arc<Configuration>,
    name: &str,
    read: impl Fn(&Section<'_>) -> Option<T>,
) -> Option<Made<T>> {
    made_with(configuration, name, &[], read)
}

/// The same with those that were `added` behind them. [`Made::nodes`] does not have
/// these.
fn made_with<T>(
    configuration: &Arc<Configuration>,
    name: &str,
    added: &[(String, Node)],
    read: impl Fn(&Section<'_>) -> Option<T>,
) -> Option<Made<T>> {
    let sections = configuration.sections.iter();
    let sections: Vec<_> = sections.filter(|one| one.name == name).collect();
    let place = sections.first().map(|first| &first.place);
    let place = place.or_else(|| added.first().map(|(_, node)| &node.place));
    let place = place?.clone();
    let mut problems = Vec::new();
    let mut parts = Vec::new();
    for section in sections {
        match &section.content {
            Ok(node) => parts.push((section.key(), node.clone())),
            Err(told) => problems.extend(told.iter().cloned()),
        }
    }
    if !problems.is_empty() {
        return Some(Made {
            place,
            value: None,
            problems,
            notes: Vec::new(),
            nodes: parts,
        });
    }
    let found = Findings::default();
    let value = read(&Section {
        nodes: parts.iter().chain(added).map(|(_, node)| node).collect(),
        found: &found,
        all: configuration,
    });
    let (problems, notes) = found.finish();
    Some(Made {
        place,
        value,
        problems,
        notes,
        nodes: parts,
    })
}

/// The file with the rules, if there is one section for them in `settings`, and it
/// names a file that says everything by itself, as Home Assistant has it.
fn rules_in_a_file(settings: &Configuration, folder: &Path) -> Option<Source> {
    let mut sections = settings.sections.iter().filter(|one| one.name == RULES);
    let (Some(only), None) = (sections.next(), sections.next()) else {
        return None;
    };
    let path = &only.file.as_ref().filter(|file| file.is_plain)?.path;
    let name = path.strip_prefix(folder).unwrap_or(path);
    let name = name.display().to_string();
    let node = Node::of_file(&only.place, &name);
    Some(Source::File {
        name,
        path: path.clone(),
        nodes: vec![(only.key(), node)],
    })
}

/// All of a section as a text, for the reader of rules.
fn as_text(section: &Section<'_>) -> Option<Text> {
    section.text()
}

impl<'r> Section<'r> {
    /// The only node in it. That it stands there more than once is told.
    #[must_use]
    pub fn one(&self) -> Option<&'r Node> {
        let (first, others) = self.nodes.split_first()?;
        for other in others {
            let what = format!(
                "this section can stand here only once; the first one is in {}",
                first.place
            );
            self.found.problem(&other.place, what);
        }
        Some(first)
    }

    /// What is in the lists of all of them.
    pub fn items(&self) -> impl Iterator<Item = &'r Node> {
        self.nodes.iter().flat_map(|node| node.items())
    }

    /// All of it as one list in a text, for a reader that takes a text.
    #[must_use]
    pub fn text(&self) -> Option<Text> {
        Node::list_of(&self.nodes).map(|list| self.text_of(&list))
    }

    /// `node`, a part of this section, as a text.
    #[must_use]
    pub fn text_of(&self, node: &Node) -> Text {
        Text {
            written: node.written(Secrets::Open),
            hiding: self.all.clone(),
        }
    }
}

/// A part of the file as a text of its own, with its secrets, and the way back.
pub struct Text {
    written: Written,
    hiding: Arc<Configuration>,
}

impl Text {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.written.text
    }

    /// Where the line of the text comes from.
    #[must_use]
    pub fn place(&self, line: usize) -> &Place {
        self.written.place(line)
    }

    /// `words` about the text without anything secret.
    #[must_use]
    pub fn hide(&self, words: &str) -> String {
        self.hiding.without_secrets(words)
    }
}

/// Everything that has been read, and what there is to say about it.
pub struct Settings {
    path: PathBuf,
    copy: PathBuf,
    what_to_do: String,
    state: State,
    /// What is wrong and what there is to know, a line for each.
    about: Vec<String>,
    as_before: Vec<String>,
    left_out: Vec<String>,
    partly: Vec<String>,
    good: Vec<(String, Node)>,
    pub rules: Rules,
    /// It takes the secrets out of what others say.
    pub hiding: Arc<Configuration>,
}

impl Settings {
    /// The lines for the start of the home, before its parts have a say.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let path = self.path.display();
        let mut lines = Vec::new();
        if self.state == State::Read {
            lines.push(format!("your home has the settings in {path}"));
        }
        lines.extend(self.about.iter().cloned());
        let mut verdict = self.verdict("starts", "goes");
        if let Some(last) = verdict.last_mut() {
            *last = format!("{last} — {}", self.what_to_do);
        }
        lines.extend(verdict);
        lines
    }

    /// What `cave-home check-config` says. The error is about a file with a
    /// mistake in it.
    fn checked(&self, clock: &Clock) -> Result<Vec<String>, Vec<String>> {
        let path = self.path.display();
        let mut lines = self.about.clone();
        let verdict = self.verdict("would start", "would go");
        let (more, rules) = automations::look(&self.rules, clock);
        lines.extend(more);
        match rules {
            Ok(rules) if verdict.is_empty() => {
                lines.push(if self.state == State::None {
                    format!("there is no file {path}: your home starts without one, with {rules}.")
                } else {
                    format!("{path} is all right, with {rules}. Your home reads it when it starts.")
                });
                Ok(lines)
            }
            rules => {
                lines.extend(verdict);
                lines.extend(rules.err());
                Err(lines)
            }
        }
    }

    /// What the mistakes have led to, none if there are none. `starts` and `goes`
    /// are the verbs.
    fn verdict(&self, starts: &str, goes: &str) -> Vec<String> {
        match self.state {
            State::Before => {
                return vec![format!(
                    "your home {goes} on with the settings it had before, kept in {}",
                    self.copy.display()
                )];
            }
            State::Lost => {
                let path = self.path.display();
                return vec![format!("your home {starts} without {path}")];
            }
            State::None | State::Read => {}
        }
        let mut lines = Vec::new();
        if !self.as_before.is_empty() {
            let (it, was) = match self.as_before.len() {
                1 => ("it", "was"),
                _ => ("they", "were"),
            };
            let names = all_of(&self.as_before);
            lines.push(format!(
                "your home {goes} on with {names} as {it} {was} before"
            ));
        }
        let without = [
            (!self.left_out.is_empty()).then(|| all_of(&self.left_out)),
            (!self.partly.is_empty()).then(|| format!("what is wrong in {}", all_of(&self.partly))),
        ];
        let without: Vec<String> = without.into_iter().flatten().collect();
        if !without.is_empty() {
            let without = without.join(", and without ");
            lines.push(format!("your home {starts} without {without}"));
        }
        lines
    }

    /// What is to be kept of all this.
    pub fn to_keep(&mut self) -> Copy {
        let is_news = self.state == State::Read;
        Copy {
            path: self.copy.clone(),
            sections: is_news.then(|| std::mem::take(&mut self.good)),
        }
    }
}

/// The sections that are all right, for the day when one is not.
pub struct Copy {
    path: PathBuf,
    /// `None` if they are those of the copy.
    sections: Option<Vec<(String, Node)>>,
}

impl Copy {
    /// Keeps them in `folder`, and `rules` with them. What there is to say if that
    /// does not work.
    #[must_use]
    pub fn keep(self, folder: &Path, rules: Vec<(String, Node)>) -> Option<String> {
        let mut sections = self.sections?;
        sections.extend(rules);
        if sections.is_empty() && !self.path.exists() {
            return None;
        }
        let text = format!("{ABOUT_THE_COPY}{}", text_of(&sections));
        let reason = kept::keep(folder, COPY_NAME, &text).err()?;
        Some(format!(
            "your home could not keep a copy of its settings in {} ({reason}) — with a mistake in \
             the file it would go back to older ones, or to none",
            self.path.display()
        ))
    }
}

/// The names in the order in which they stand in the file.
fn in_order(mut names: Vec<(Place, String)>) -> Vec<String> {
    names.sort();
    names.into_iter().map(|(_, name)| name).collect()
}

/// `a`, `b` and `c`.
fn all_of(names: &[String]) -> String {
    let mut sentence = String::new();
    for (index, name) in names.iter().enumerate() {
        sentence.push_str(match index {
            0 => "",
            _ if index + 1 == names.len() => " and ",
            _ => ", ",
        });
        sentence.push('`');
        sentence.push_str(name);
        sentence.push('`');
    }
    sentence
}

/// What a person reads who looks for a home in `folder`, where there is nothing.
pub(crate) fn no_home_in(folder: &Path) -> String {
    format!(
        "There is no home in `{}` yet. Start it once, or say where it is with `--data-dir`.",
        folder.display()
    )
}

/// An error if whoever has typed a command cannot read the settings in `folder`, or
/// if there is no home.
pub(crate) fn is_there(folder: &Path) -> Result<(), String> {
    match fs::read_dir(folder).map_err(|error| error.kind()) {
        Err(ErrorKind::PermissionDenied) => Err(format!(
            "the settings in `{}` are for the user your home runs as: put `sudo` in front of this \
             command",
            folder.display()
        )),
        Err(ErrorKind::NotFound | ErrorKind::NotADirectory) => Err(no_home_in(folder)),
        _ => Ok(()),
    }
}

/// What `cave-home check-config` says about the files in `folder`. They are read
/// as at a start, nothing is started, and nothing is changed: a home can be
/// running meanwhile.
///
/// # Errors
/// What it says about files with a mistake in them, or without a home.
pub fn check(folder: &Path) -> Result<String, String> {
    let settings = check_settings(folder);
    if fs::read_dir(folder).is_err() {
        return settings;
    }
    // With a mistake in one of these a home does not start at all.
    let sign_ins = [
        crate::sign_in::SignIn::look(folder).err(),
        cave_home_portal_server::SignIn::look(folder).err(),
    ];
    let wrong = sign_ins.iter().flatten().map(ToString::to_string);
    let wrong: Vec<String> = wrong.collect();
    if wrong.is_empty() {
        return settings;
    }
    let settings = settings.unwrap_or_else(|said| said);
    Err([vec![settings], wrong].concat().join("\n"))
}

/// The part of [`check`] about the settings and the rules.
fn check_settings(folder: &Path) -> Result<String, String> {
    is_there(folder)?;
    let mut reading = Reading::of(folder);
    let home = HomeSettings::read(&mut reading);
    let page = PageSettings::read(&mut reading);
    let _ = DeviceSettings::read(&mut reading);
    for part in crate::adapters::read(&mut reading, &home, |_| true) {
        reading.of_other_files.extend(part.advice(folder));
    }
    let checked = reading.finish().checked(&home.clock());
    let certificate = page.certificate;
    let certificate = certificate.map(|files| Pair::read_in_time(&files, SystemTime::now()));
    let checked = match (checked, certificate) {
        (Ok(mut lines) | Err(mut lines), Some(Err(trouble))) => {
            lines.push(format!(
                "{trouble} — with that, your home would show a certificate of its own"
            ));
            Err(lines)
        }
        (checked, _) => checked,
    };
    checked
        .map(|lines| lines.join("\n"))
        .map_err(|lines| lines.join("\n"))
}

/// For the tests of whoever reads a section.
#[cfg(test)]
pub mod testing {
    use super::{Reading, Settings};
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A home whose `configuration.yaml` has this text.
    ///
    /// # Errors
    /// There is no room for it on the disk.
    pub fn home_with(text: &str) -> std::io::Result<Reading> {
        home_of(&[("configuration.yaml", text)])
    }

    /// A home with these files, each with its name and its text.
    ///
    /// # Errors
    /// There is no room for them on the disk.
    pub fn home_of(files: &[(&str, &str)]) -> std::io::Result<Reading> {
        /// Tells the folders of one test process apart.
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-settings-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        for (name, text) in files {
            fs::write(folder.join(name), text)?;
        }
        // The copy is read when somebody asks for it.
        let reading = Reading::of(&folder);
        let _ = reading.earlier();
        fs::remove_dir_all(&folder)?;
        Ok(reading)
    }

    /// What there is to say about the text, without the name of the file, which
    /// stands in front of every line.
    pub fn told(reading: Reading) -> Vec<String> {
        let settings: Settings = reading.finish();
        let lines = settings.about.iter();
        lines
            .map(|line| line.replacen("configuration.yaml, ", "", 1))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Home Assistant makes a file for the rooms of some sections, and they are
    /// empty until somebody needs them.
    #[test]
    fn what_a_home_does_nothing_with_is_told_unless_it_is_empty_for_everybody()
    -> std::io::Result<()> {
        let text = "script: []\nscene:\ngroup: {}\ncloud:\nlight: [{platform: x}]\nmap: {}\n\
                    default_config:\n";
        assert_eq!(
            testing::told(testing::home_with(text)?),
            [
                "line 4: your home does nothing with `cloud` yet",
                "line 5: your home does nothing with `light` yet",
                "line 6: your home does nothing with `map` yet",
            ]
        );
        Ok(())
    }

    #[test]
    fn the_command_names_the_folder_unless_it_is_the_usual_one() {
        for (folder, expected) in [
            ("/var/lib/cave-home", "cave-home check-config"),
            ("/srv/home", "cave-home check-config --data-dir /srv/home"),
            (
                "/srv/my home",
                "cave-home check-config --data-dir '/srv/my home'",
            ),
        ] {
            assert_eq!(check_of(Path::new(folder)), expected);
        }
    }

    #[test]
    fn names_stand_in_a_sentence() {
        let names = ["zone", "knx", "person"].map(str::to_owned);
        for (count, expected) in [
            (1, "`zone`"),
            (2, "`zone` and `knx`"),
            (3, "`zone`, `knx` and `person`"),
        ] {
            assert_eq!(all_of(&names[..count]), expected);
        }
    }
}
