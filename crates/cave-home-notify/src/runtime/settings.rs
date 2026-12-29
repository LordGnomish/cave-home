// SPDX-License-Identifier: Apache-2.0
//! `notifications.yaml`: who is at home, who may read and write what, and by
//! which other ways messages go out.

use super::yaml::{self, Node, Value};
use super::{journal, times};
use crate::{Access, Lang, Priority, Topic, Who};
use cave_home_core::util::slugify;
use reqwest::Url;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, ErrorKind};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "notifications.yaml";

/// The name of the file with the passwords for the other ways, in the data
/// folder as well.
pub const SECRETS_NAME: &str = "notifications-secrets.yaml";

/// The longest file that is read.
const LONGEST: u64 = 256 * 1024;

/// How many people, topics, programs and other ways there can be of each.
const MOST: usize = 100;

/// The service that writes to everybody, and what stands for all people among
/// those who may read or write.
pub const FAMILY: &str = "family";
/// What stands for everybody, also without signing in.
const EVERYBODY: &str = "everybody";

/// Names that mean something else in the home.
const WORDS: [&str; 7] = [
    FAMILY,
    EVERYBODY,
    "all",
    "none",
    "notify",
    "send_message",
    "persistent_notification",
];

/// Names that are pages of a server for the ntfy app, and can be no topics
/// there.
pub const PAGES: [&str; 10] = [
    "docs", "static", "file", "app", "metrics", "account", "settings", "signup", "login", "v1",
];

/// Something a person has to change in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Counted from 1.
    pub line: usize,
    /// What it is, in a sentence.
    pub text: String,
}

impl Problem {
    pub(super) fn new(line: usize, text: impl Into<String>) -> Self {
        Self {
            line,
            text: text.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.text)
    }
}

/// Why the settings cannot be used. The text is for the person who wrote
/// them, one sentence to a line.
#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("`{}` cannot be read ({reason}) — make it readable for cave-home", path.display())]
    Unreadable { path: PathBuf, reason: io::Error },
    #[error(
        "`{}` is too long, or it is not text in UTF-8 — open it in an editor and look what is in \
         it", path.display()
    )]
    NoText { path: PathBuf },
    #[error(
        "other users of this computer can read or change `{0}` — make it private with \
         `chmod 600 {0}`, and change the passwords in it if somebody may have seen them",
        path.display()
    )]
    OpenToOthers { path: PathBuf },
    #[error("{}", lines(name, problems))]
    Problems {
        name: &'static str,
        problems: Vec<Problem>,
    },
}

fn lines(name: &str, problems: &[Problem]) -> String {
    let lines: Vec<String> = problems
        .iter()
        .map(|problem| format!("{name}, {problem}"))
        .collect();
    lines.join("\n")
}

/// What is in `notifications.yaml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Where the phones find the hub: `http://192.0.2.10:2586`.
    pub(super) address: String,
    pub(super) people: Vec<Person>,
    pub(super) programs: BTreeSet<String>,
    pub(super) ways: Vec<Way>,
    pub(super) upstream: Option<String>,
    /// For how many seconds the home does not say the same again: the same words
    /// with the same `data`, unless something else with this tag came after it.
    pub(super) no_repeats_within: u64,
    pub(super) access: Access,
    /// What the home says by itself is in it.
    pub(super) language: Lang,
}

/// Somebody who lives here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// The name of the topic, the account and the service.
    pub id: String,
    pub name: String,
    /// The room whose messages they have, by its name or its id.
    pub room: Option<String>,
    /// The other ways their messages take, each from a priority on. A message to
    /// several people goes once to a way that they share, as that of the first.
    pub also: Vec<(String, Priority)>,
}

/// Another way out of the home.
#[derive(Clone, PartialEq, Eq)]
pub struct Way {
    pub name: String,
    pub kind: Kind,
    /// A file with a certificate that is trusted besides those everybody
    /// trusts.
    pub certificate: Option<PathBuf>,
    /// The password, or the token.
    pub secret: Option<String>,
}

impl Way {
    /// Whether messages leave the home by it without encryption. An e-mail never does.
    fn is_in_the_clear(&self) -> bool {
        let address = match &self.kind {
            Kind::Ntfy { server, .. } => server,
            Kind::Webhook { address } => address,
            Kind::Email { .. } => return false,
        };
        let url = Url::parse(address)
            .ok()
            .filter(|url| url.scheme() == "http");
        url.is_some_and(|url| url.host_str().is_some_and(|it| !is_at_home(it)))
    }
}

/// How names end that are those of a home network: those the devices give themselves,
/// those that are kept for it (RFC 8375, and `internal` by ICANN), and those that
/// routers give. `fritz.box` is a name on the internet as well; in a home with that
/// router it is the router that answers for it.
const HOME_NAMES: [&str; 5] = ["local", "home.arpa", "internal", "lan", "fritz.box"];

/// Whether the host `host` of an address is one of a home network: a number that is
/// only for those, one of [`HOME_NAMES`], or one word. It has small letters, as in every
/// address that was read.
fn is_at_home(host: &str) -> bool {
    let number = host.trim_matches(['[', ']']).parse::<IpAddr>();
    match number.map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_unique_local() || ip.is_loopback() || ip.is_unicast_link_local()
        }
        Err(_) => {
            let name = host.trim_end_matches('.');
            let has_end = |end: &str| {
                let before = name.strip_suffix(end);
                before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
            };
            !name.contains('.') || HOME_NAMES.into_iter().any(has_end)
        }
    }
}

/// Shows which one it is. Its secret is not for others, and the address of a
/// webhook often has one in it.
impl fmt::Debug for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Way")
            .field("name", &self.name)
            .field("has_secret", &self.secret.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Kind {
    /// Another server for the ntfy app.
    Ntfy {
        server: String,
        topic: String,
    },
    Webhook {
        address: String,
    },
    Email {
        server: String,
        port: u16,
        /// Whether the talk begins without encryption and changes to it before
        /// anything is said. Without encryption there is no talk.
        starttls: bool,
        user: Option<String>,
        from: String,
        to: String,
    },
}

impl Settings {
    /// The settings in the folder at `folder`, with the passwords from the
    /// file next to them. `None` if there are none.
    ///
    /// # Errors
    /// What a person has to change.
    pub fn read(folder: &Path) -> Result<Option<Self>, SettingsError> {
        let Some(text) = text_in(&folder.join(FILE_NAME))? else {
            return Ok(None);
        };
        let mut settings = Self::from_text(&text).map_err(|problems| SettingsError::Problems {
            name: FILE_NAME,
            problems,
        })?;
        let path = folder.join(SECRETS_NAME);
        let secrets = text_in(&path)?.unwrap_or_default();
        if !secrets.is_empty()
            && journal::is_open_to_others(&path).map_err(|reason| SettingsError::Unreadable {
                path: path.clone(),
                reason,
            })?
        {
            return Err(SettingsError::OpenToOthers { path });
        }
        settings
            .take_secrets(&secrets)
            .map_err(|problems| SettingsError::Problems {
                name: SECRETS_NAME,
                problems,
            })?;
        Ok(Some(settings))
    }

    /// The same for a family that speaks `language`. Without it that is English.
    #[must_use]
    pub const fn in_language(mut self, language: Lang) -> Self {
        self.language = language;
        self
    }

    /// What a person may want to change, a sentence for each. It works as it is, and
    /// the log says it at every start.
    #[must_use]
    pub fn remarks(&self) -> Vec<String> {
        let ways = self.ways.iter().filter(|way| way.is_in_the_clear());
        let remark = |way: &Way| {
            let what = if way.secret.is_some() {
                "the messages and the password of"
            } else {
                "the messages of"
            };
            format!(
                "{what} `{}` leave your home without encryption: whoever is on the way can read \
                 them — write `https://` before its address if it has that",
                way.name
            )
        };
        ways.map(remark).collect()
    }

    /// The settings in `text`, without passwords.
    ///
    /// # Errors
    /// Everything a person has to change in it, by line.
    pub fn from_text(text: &str) -> Result<Self, Vec<Problem>> {
        let root = yaml::read(text).map_err(|problem| vec![problem])?;
        let mut reader = Reader::default();
        let settings = root.as_ref().and_then(|root| reader.settings(root));
        if root.is_none() {
            reader.tell(1, "there is nothing in this file yet");
        }
        reader.problems.sort_by_key(|problem| problem.line);
        match settings {
            Some(settings) if reader.problems.is_empty() => Ok(settings),
            _ => Err(reader.problems),
        }
    }

    /// Take the passwords in `text`, one for each way that has one.
    fn take_secrets(&mut self, text: &str) -> Result<(), Vec<Problem>> {
        let root = yaml::read(text).map_err(|problem| vec![problem])?;
        let mut reader = Reader::default();
        let fields = match root {
            None => Vec::new(),
            Some(Node {
                value: Value::Fields(fields),
                ..
            }) => fields,
            Some(node) => {
                reader.tell(
                    node.line,
                    "here stands the name of a way, a colon, and its password",
                );
                Vec::new()
            }
        };
        for (name, line, value) in fields {
            let Some(secret) = reader.text(&value, &name) else {
                continue;
            };
            match self.ways.iter_mut().find(|way| way.name == name) {
                Some(way) => way.secret = Some(secret),
                None => reader.tell(
                    line,
                    format!("there is no `{name}` among the `other_ways` in {FILE_NAME}"),
                ),
            }
        }
        for way in &self.ways {
            let needs_one = matches!(way.kind, Kind::Email { user: Some(_), .. });
            if needs_one && way.secret.is_none() {
                reader.tell(
                    1,
                    format!(
                        "the password for `{0}` is missing — write a line `{0}: \"…\"`",
                        way.name
                    ),
                );
            }
        }
        if reader.problems.is_empty() {
            Ok(())
        } else {
            Err(reader.problems)
        }
    }

    /// Everybody who can sign in.
    pub(super) fn accounts(&self) -> BTreeSet<String> {
        let people = self.people.iter().map(|person| person.id.clone());
        people.chain(self.programs.iter().cloned()).collect()
    }
}

/// The text in the file at `path`, `None` if there is no such file.
fn text_in(path: &Path) -> Result<Option<String>, SettingsError> {
    let unreadable = |reason| SettingsError::Unreadable {
        path: path.to_owned(),
        reason,
    };
    let no_text = || SettingsError::NoText {
        path: path.to_owned(),
    };
    // Looked at before it is opened: a named pipe say might wait for ever.
    match std::fs::metadata(path) {
        Ok(found) if !found.is_file() || found.len() > LONGEST => return Err(no_text()),
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    }
    let content = std::fs::read(path).map_err(unreadable)?;
    String::from_utf8(content).map(Some).map_err(|_| no_text())
}

/// The fields of a block, by name.
struct Fields<'n> {
    line: usize,
    fields: BTreeMap<&'n str, &'n Node>,
}

/// Reads on after a problem, so that a person hears of all of them.
#[derive(Default)]
struct Reader {
    problems: Vec<Problem>,
}

impl Reader {
    fn tell(&mut self, line: usize, text: impl Into<String>) {
        self.problems.push(Problem::new(line, text));
    }

    /// The fields of `node`, which can be those of `known`.
    fn fields<'n>(&mut self, node: &'n Node, known: &[&str]) -> Option<Fields<'n>> {
        let Value::Fields(given) = &node.value else {
            self.tell(node.line, format!("here stand fields: {}", listed(known)));
            return None;
        };
        let mut fields = BTreeMap::new();
        for (name, line, value) in given {
            if known.contains(&name.as_str()) {
                fields.insert(name.as_str(), value);
            } else if matches!(name.as_str(), "password" | "token" | "secret") {
                self.tell(
                    *line,
                    format!(
                        "a password does not belong into this file, which others may read — write \
                         it into {SECRETS_NAME}, behind the name of this way"
                    ),
                );
            } else {
                self.tell(
                    *line,
                    format!("`{name}` means nothing here; there are {}", listed(known)),
                );
            }
        }
        Some(Fields {
            line: node.line,
            fields,
        })
    }

    /// The text `node` is.
    fn text(&mut self, node: &Node, name: &str) -> Option<String> {
        match &node.value {
            Value::Text(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
            Value::Text(_) | Value::Nothing => {
                self.tell(node.line, format!("there is nothing behind `{name}`"));
                None
            }
            _ => {
                self.tell(node.line, format!("behind `{name}` stands one text"));
                None
            }
        }
    }

    fn maybe(&mut self, fields: &Fields<'_>, name: &str) -> Option<String> {
        self.text(fields.fields.get(name)?, name)
    }

    fn need(&mut self, fields: &Fields<'_>, name: &str) -> Option<String> {
        if !fields.fields.contains_key(name) {
            self.tell(fields.line, format!("`{name}` is missing here"));
        }
        self.maybe(fields, name)
    }

    /// The items of the list behind `name`. One thing is a list as well.
    fn items<'n>(&mut self, fields: &Fields<'n>, name: &str) -> Vec<&'n Node> {
        let Some(&node) = fields.fields.get(name) else {
            return Vec::new();
        };
        match &node.value {
            Value::Nothing => Vec::new(),
            Value::List(items) if items.len() > MOST => {
                self.tell(node.line, format!("there can be {MOST} of `{name}`"));
                Vec::new()
            }
            Value::List(items) => items.iter().collect(),
            _ => vec![node],
        }
    }

    fn settings(&mut self, root: &Node) -> Option<Settings> {
        let known = [
            "address",
            "people",
            "topics",
            "programs",
            "other_ways",
            "upstream-base-url",
            "no_repeats_within",
        ];
        let fields = self.fields(root, &known)?;
        let address = self.need(&fields, "address");
        let address = address.and_then(|address| {
            let line = fields.fields["address"].line;
            self.server(line, &address)
        });
        let ways = self.ways(&fields);
        let mut names = BTreeMap::new();
        let people = self.people(&fields, &ways, &mut names);
        if people.is_empty() && self.problems.is_empty() {
            self.tell(fields.line, "`people` is missing: who is to get messages?");
        }
        let programs = self.programs(&fields, &mut names);
        let access = self.topics(&fields, &people, &programs, &mut names);
        let upstream = self.maybe(&fields, "upstream-base-url").and_then(|text| {
            let line = fields.fields["upstream-base-url"].line;
            self.server(line, &text)
        });
        let pause = self.maybe(&fields, "no_repeats_within").map(|text| {
            let line = fields.fields["no_repeats_within"].line;
            let seconds = text.parse().ok().or_else(|| times::length(&text));
            seconds.unwrap_or_else(|| {
                self.tell(line, format!("`{text}` is no length of time; `30s` is one"));
                0
            })
        });
        Some(Settings {
            address: address?,
            people,
            programs,
            ways,
            upstream,
            no_repeats_within: pause.unwrap_or(0),
            access,
            language: Lang::En,
        })
    }

    /// An address of a server without anything behind it, without the last
    /// `/`.
    fn server(&mut self, line: usize, text: &str) -> Option<String> {
        let url = self.address(line, text)?;
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            self.tell(
                line,
                format!(
                    "behind the name in `{}` stands nothing more than a number",
                    shown(text)
                ),
            );
            return None;
        }
        // As it is written: a phone makes its topic out of the same text.
        Some(text.trim_end_matches('/').to_owned())
    }

    fn address(&mut self, line: usize, text: &str) -> Option<Url> {
        let url = Url::parse(text).ok();
        let url = url.filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
        if url.is_none() {
            self.tell(
                line,
                format!(
                    "`{}` is no address; `http://hub.example.org:2586` is one",
                    shown(text)
                ),
            );
        }
        let url = url?;
        if !url.username().is_empty() || url.password().is_some() {
            self.tell(
                line,
                format!(
                    "a password does not belong into an address — write it into {SECRETS_NAME}"
                ),
            );
            return None;
        }
        Some(url)
    }

    /// Whether `id` can be the name of something new, and if so, it is.
    fn is_new(&mut self, line: usize, id: &str, names: &mut BTreeMap<String, usize>) -> bool {
        if Topic::new(id).is_err() {
            self.tell(
                line,
                format!(
                    "`{id}` cannot be a name: up to 64 letters from a to z, digits, `_` and `-`"
                ),
            );
            return false;
        }
        if WORDS.contains(&id) || PAGES.contains(&id) {
            self.tell(line, format!("`{id}` means something else already"));
            return false;
        }
        if let Some(first) = names.get(id) {
            self.tell(line, format!("the name `{id}` is taken in line {first}"));
            return false;
        }
        names.insert(id.to_owned(), line);
        true
    }

    fn people(
        &mut self,
        fields: &Fields<'_>,
        ways: &[Way],
        names: &mut BTreeMap<String, usize>,
    ) -> Vec<Person> {
        let mut people = Vec::new();
        for node in self.items(fields, "people") {
            let Some(fields) = self.fields(node, &["name", "id", "room", "also"]) else {
                continue;
            };
            let Some(name) = self.need(&fields, "name") else {
                continue;
            };
            let id = if let Some(node) = fields.fields.get("id") {
                let Some(id) = self.text(node, "id") else {
                    continue;
                };
                // It is the name of a service of the home as well.
                if slugify(&id) != id {
                    self.tell(
                        node.line,
                        format!("`{id}` cannot be an `id`: small letters, digits and `_`"),
                    );
                    continue;
                }
                id
            } else {
                let id = slugify(&name);
                if matches!(id.as_str(), "" | "unknown") {
                    self.tell(
                        node.line,
                        format!("give `{name}` an `id` of small letters, for the app"),
                    );
                    continue;
                }
                id
            };
            let room = self.maybe(&fields, "room");
            let also = self.also(&fields, ways);
            if self.is_new(node.line, &id, names) {
                people.push(Person {
                    id,
                    name,
                    room,
                    also,
                });
            }
        }
        people
    }

    fn also(&mut self, fields: &Fields<'_>, ways: &[Way]) -> Vec<(String, Priority)> {
        let mut also: Vec<(String, Priority)> = Vec::new();
        for node in self.items(fields, "also") {
            let (way, from) = if matches!(node.value, Value::Fields(_)) {
                let Some(fields) = self.fields(node, &["way", "from_priority"]) else {
                    continue;
                };
                let Some(way) = self.need(&fields, "way") else {
                    continue;
                };
                let from = self.maybe(&fields, "from_priority");
                let from = from.map(|text| {
                    priority(&text).unwrap_or_else(|| {
                        let words = "min, low, default, high, max, or 1 to 5";
                        self.tell(node.line, format!("`{text}` is no priority: {words}"));
                        Priority::Min
                    })
                });
                (way, from.unwrap_or(Priority::Min))
            } else {
                let Some(way) = self.text(node, "also") else {
                    continue;
                };
                (way, Priority::Min)
            };
            if ways.iter().all(|known| known.name != way) {
                self.tell(node.line, format!("there is no `{way}` among `other_ways`"));
            } else if also.iter().any(|(other, _)| *other == way) {
                self.tell(node.line, format!("`{way}` stands here twice"));
            } else {
                also.push((way, from));
            }
        }
        also
    }

    fn programs(
        &mut self,
        fields: &Fields<'_>,
        names: &mut BTreeMap<String, usize>,
    ) -> BTreeSet<String> {
        let mut programs = BTreeSet::new();
        for node in self.items(fields, "programs") {
            if let Some(name) = self.text(node, "programs") {
                if self.is_new(node.line, &name, names) {
                    programs.insert(name);
                }
            }
        }
        programs
    }

    /// Who may read and write what: everybody the messages for themselves, and
    /// whatever `topics` says.
    fn topics(
        &mut self,
        fields: &Fields<'_>,
        people: &[Person],
        programs: &BTreeSet<String>,
        names: &mut BTreeMap<String, usize>,
    ) -> Access {
        let mut access = Access::default();
        for person in people {
            let only = Who::named([person.id.as_str()]);
            access.open(&person.id, only.clone(), only);
        }
        for node in self.items(fields, "topics") {
            let Some(fields) = self.fields(node, &["name", "read", "write"]) else {
                continue;
            };
            let Some(name) = self.need(&fields, "name") else {
                continue;
            };
            let read = self.who(&fields, "read", people, programs);
            let write = self.who(&fields, "write", people, programs);
            if self.is_new(node.line, &name, names) {
                access.open(name, read, write);
            }
        }
        access
    }

    fn who(
        &mut self,
        fields: &Fields<'_>,
        field: &str,
        people: &[Person],
        programs: &BTreeSet<String>,
    ) -> Who {
        let mut names = BTreeSet::new();
        for node in self.items(fields, field) {
            let Some(name) = self.text(node, field) else {
                continue;
            };
            let is_known = |name| people.iter().any(|it| it.id == name) || programs.contains(name);
            match name.as_str() {
                EVERYBODY => return Who::everybody(),
                FAMILY => names.extend(people.iter().map(|person| person.id.clone())),
                other if is_known(other) => {
                    names.insert(name);
                }
                _ => self.tell(
                    node.line,
                    format!(
                        "there is nobody `{name}` among `people` and `programs`; `{FAMILY}` is all \
                         people, `{EVERYBODY}` also those who do not sign in"
                    ),
                ),
            }
        }
        Who::named(names)
    }

    fn ways(&mut self, fields: &Fields<'_>) -> Vec<Way> {
        let mut ways = Vec::new();
        let mut names = BTreeMap::new();
        for node in self.items(fields, "other_ways") {
            let kind = match &node.value {
                Value::Fields(fields) => fields.iter().find(|(name, ..)| name == "type"),
                _ => None,
            };
            let kind = kind.and_then(|(_, _, node)| match &node.value {
                Value::Text(text) => Some(text.as_str()),
                _ => None,
            });
            let known: &[&str] = match kind {
                Some("email") => &[
                    "name",
                    "type",
                    "server",
                    "port",
                    "encryption",
                    "user",
                    "from",
                    "to",
                    "certificate",
                ],
                Some("ntfy" | "webhook") => &["name", "type", "address", "certificate"],
                _ => {
                    self.tell(node.line, "`type` is `ntfy`, `webhook` or `email` here");
                    continue;
                }
            };
            let Some(fields) = self.fields(node, known) else {
                continue;
            };
            let name = self.need(&fields, "name");
            let kind = match kind {
                Some("email") => self.email(&fields),
                Some("ntfy") => self.ntfy(&fields),
                _ => self.webhook(&fields),
            };
            let certificate = self.maybe(&fields, "certificate").map(PathBuf::from);
            let (Some(name), Some(kind)) = (name, kind) else {
                continue;
            };
            if self.is_new(node.line, &name, &mut names) {
                ways.push(Way {
                    name,
                    kind,
                    certificate,
                    secret: None,
                });
            }
        }
        ways
    }

    fn webhook(&mut self, fields: &Fields<'_>) -> Option<Kind> {
        let address = self.need(fields, "address")?;
        let address = self.address(fields.fields["address"].line, &address)?;
        Some(Kind::Webhook {
            address: address.into(),
        })
    }

    fn ntfy(&mut self, fields: &Fields<'_>) -> Option<Kind> {
        let text = self.need(fields, "address")?;
        let line = fields.fields["address"].line;
        self.address(line, &text)?;
        let split = text.rsplit_once('/');
        let split = split.filter(|(server, topic)| {
            Topic::new(*topic).is_ok()
                && Url::parse(server).is_ok_and(|url| url.has_host() && url.path() == "/")
        });
        let Some((server, topic)) = split else {
            self.tell(
                line,
                format!(
                    "`{}` is the address of a server without a topic, or with more than that; \
                     `https://ntfy.example.org/cellar` is one with a topic",
                    shown(&text)
                ),
            );
            return None;
        };
        Some(Kind::Ntfy {
            server: server.to_owned(),
            topic: topic.to_owned(),
        })
    }

    fn email(&mut self, fields: &Fields<'_>) -> Option<Kind> {
        let server = self.need(fields, "server");
        let from = self.mailbox(fields, "from");
        let to = self.mailbox(fields, "to");
        let user = self.maybe(fields, "user");
        let encryption = self.maybe(fields, "encryption");
        let starttls = match encryption.as_deref() {
            None | Some("tls") => false,
            Some("starttls") => true,
            Some(other) => {
                self.tell(
                    fields.fields["encryption"].line,
                    format!("`{other}` is not `tls` or `starttls`; without it no e-mail is sent"),
                );
                return None;
            }
        };
        let port = self.maybe(fields, "port").map(|text| {
            text.parse()
                .ok()
                .filter(|port| *port > 0)
                .unwrap_or_else(|| {
                    let line = fields.fields["port"].line;
                    self.tell(line, format!("`{text}` is no port: a number up to 65535"));
                    0
                })
        });
        Some(Kind::Email {
            server: server?,
            port: port.unwrap_or(if starttls { 587 } else { 465 }),
            starttls,
            user,
            from: from?,
            to: to?,
        })
    }

    fn mailbox(&mut self, fields: &Fields<'_>, name: &str) -> Option<String> {
        let text = self.need(fields, name)?;
        if text.parse::<lettre::message::Mailbox>().is_err() {
            let line = fields.fields[name].line;
            self.tell(line, format!("`{text}` is no e-mail address"));
            return None;
        }
        Some(text)
    }
}

/// The address `text` up to the name of its server, if there is one that looks like
/// a name. That is enough to find it in the file, and there is its line.
fn shown(text: &str) -> String {
    const ENDS: [char; 4] = ['/', '\\', '?', '#'];
    let scheme = text.find("://").filter(|at| !text[..*at].contains(ENDS));
    // Without one it may be something that is no address at all.
    let Some(scheme) = scheme.filter(|_| !text.contains('@')) else {
        return "…".to_owned();
    };
    let start = scheme + 3;
    let end = text[start..].find(ENDS).map(|end| start + end);
    // A single word can be anything that somebody has put there by mistake.
    if !text[start..end.unwrap_or(text.len())].contains('.') {
        return "…".to_owned();
    }
    end.map_or_else(|| text.to_owned(), |end| format!("{}/…", &text[..end]))
}

/// The names in one line.
fn listed(names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(", ")
}

/// The priority with this number, or with one of the names ntfy has for them.
pub fn priority(text: &str) -> Option<Priority> {
    match text.trim().to_lowercase().as_str() {
        "1" | "min" => Some(Priority::Min),
        "2" | "low" => Some(Priority::Low),
        "3" | "default" => Some(Priority::Default),
        "4" | "high" => Some(Priority::High),
        "5" | "max" | "urgent" => Some(Priority::Max),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: &str = "\
address: http://hub.example.org:2586/
people:
  - name: Anna
  - name: Zoë Çelik
    also:
      - zoe_mail
      - way: cabin
        from_priority: high
topics:
  - name: doorbell
    read: family
    write: [gate]
  - name: weather
    read: everybody
programs: [gate]
other_ways:
  - name: zoe_mail
    type: email
    server: mail.example.org
    user: hub@example.org
    from: Our home <hub@example.org>
    to: zoe@example.org
  - name: cabin
    type: ntfy
    address: https://ntfy.example.net/cabin
  - name: board
    type: webhook
    address: https://example.net/hook?home=1
upstream-base-url: https://ntfy.example.com
no_repeats_within: 1m
";

    fn text(problems: &[Problem]) -> String {
        lines("x", problems)
    }

    #[test]
    fn a_whole_file_is_read() -> Result<(), String> {
        let mut settings = Settings::from_text(WHOLE).map_err(|it| text(&it))?;
        assert_eq!(settings.address, "http://hub.example.org:2586");
        assert_eq!(settings.people[1].id, "zoe_celik");
        assert_eq!(
            settings.people[1].also,
            [
                ("zoe_mail".to_owned(), Priority::Min),
                ("cabin".to_owned(), Priority::High)
            ]
        );
        assert_eq!(settings.no_repeats_within, 60);
        assert_eq!(
            settings.upstream.as_deref(),
            Some("https://ntfy.example.com")
        );
        assert!(matches!(
            settings.ways[0].kind,
            Kind::Email {
                port: 465,
                starttls: false,
                ..
            }
        ));
        let access = &settings.access;
        assert!(access.may_read("anna", Some("anna")));
        assert!(!access.may_read("anna", Some("zoe_celik")));
        assert!(access.may_read("doorbell", Some("zoe_celik")));
        assert!(access.may_write("doorbell", Some("gate")));
        assert!(!access.may_write("doorbell", Some("anna")));
        assert!(access.may_read("weather", None));
        assert!(!access.may_write("weather", Some("anna")));
        settings
            .take_secrets("zoe_mail: \"a word\"\n")
            .map_err(|it| text(&it))?;
        assert_eq!(settings.ways[0].secret.as_deref(), Some("a word"));
        Ok(())
    }

    /// Each with the line and a word of what is said about it.
    #[test]
    fn a_mistake_has_its_line() {
        let wrong = [
            ("", 1, "nothing in this file"),
            ("- a", 1, "here stand fields"),
            ("people: [{name: Anna}]", 1, "`address` is missing"),
            ("address: http://h", 1, "`people` is missing"),
            ("address: hub\npeople: [{name: A}]", 1, "no address"),
            (
                "address: http://h/x\npeople: [{name: A}]",
                1,
                "nothing more",
            ),
            ("address: http://a:b@h\npeople: [{name: A}]", 1, "password"),
            ("address: http://h\nadress: x", 2, "`adress` means nothing"),
            ("address: http://h\npeople:\n  - nam: A", 3, "`nam` means"),
            ("address: http://h\npeople:\n  - name:", 3, "nothing behind"),
            ("address: http://h\npeople:\n  - name: [A]", 3, "one text"),
            ("address: http://h\npeople:\n  - name: 🙂", 3, "an `id`"),
            (
                "address: http://h\npeople:\n  - name: A\n    id: B",
                4,
                "cannot be an `id`",
            ),
            (
                "address: http://h\npeople:\n  - name: A\n  - name: a",
                4,
                "taken in line 3",
            ),
            (
                "address: http://h\npeople:\n  - name: Family",
                3,
                "something else",
            ),
            (
                "address: http://h\npeople:\n  - name: A\n    also: b",
                4,
                "no `b` among",
            ),
            (
                "address: http://h\npeople: [{name: A}]\ntopics:\n  - name: t\n    read: b",
                5,
                "nobody `b`",
            ),
            (
                "address: http://h\npeople: [{name: A}]\nprograms:\n  - a b",
                4,
                "cannot be a name",
            ),
            (
                "address: http://h\nother_ways:\n  - type: fax",
                3,
                "`type` is",
            ),
            (
                "address: http://h\nother_ways:\n  - name: m\n    type: email\n    password: x",
                5,
                "does not belong",
            ),
            (
                "address: http://h\nother_ways:\n  - name: m\n    type: ntfy\n    address: http://h",
                5,
                "without a topic",
            ),
            ("address: http://h\nno_repeats_within: long", 2, "no length"),
            ("address: http://h\nupstream-base-url: x", 2, "no address"),
        ];
        for (file, line, expected) in wrong {
            let problems = Settings::from_text(file).err().unwrap_or_default();
            let is_told = problems
                .iter()
                .any(|problem| problem.line == line && problem.text.contains(expected));
            assert!(is_told, "{file}\n{}", text(&problems));
        }
    }

    /// An address is named up to the name of its server.
    #[test]
    fn an_address_is_named_by_its_server() {
        let nothing = "`…`";
        let ways = [
            ("webhook", "ftp://example.com/a/b", "`ftp://example.com/…`"),
            ("webhook", r"ftp://example.com\a\b", "`ftp://example.com/…`"),
            ("webhook", "ftp://example.com?a=b", "`ftp://example.com/…`"),
            ("ntfy", "https://example.com/a/b", "`https://example.com/…`"),
            // Whatever has no scheme may be something else than an address.
            ("webhook", "hooks.example.com/a/b", nothing),
            ("webhook", "hooks.example.com?a=b", nothing),
            ("webhook", "hooks.example.com/a/b?to=http://x/a", nothing),
            ("webhook", "hooks.example.com?to=http://a/b", nothing),
            ("webhook", "hooks.example.com#://a/b", nothing),
            ("webhook", r"hooks.example.com\a\b", nothing),
            ("webhook", r"hooks.example.com\://a/b", nothing),
            ("webhook", "example.com", nothing),
            ("webhook", "abc.abc.abc", nothing),
            ("webhook", "abc", nothing),
            ("webhook", "abc:1", nothing),
            ("webhook", "/a/b", nothing),
            // Nor is a word in the place of the server one for sure.
            ("ntfy", "https://abc", nothing),
            ("ntfy", "https://abc/a/b", nothing),
            ("webhook", "ftp://abc:1/a/b", nothing),
            ("ntfy", "https://example.com", "`https://example.com`"),
            ("webhook", "a:b/c@example.com/d", nothing),
            ("webhook", "ftp://a:abc@example.com/d", nothing),
        ];
        for (kind, address, expected) in ways {
            let file = format!(
                "address: http://h\npeople: [{{name: A}}]\nother_ways:\n  - name: m\n    type: \
                 {kind}\n    address: {address}\n"
            );
            let problems = Settings::from_text(&file).err().unwrap_or_default();
            let said = text(&problems);
            assert!(said.contains(expected), "{address}: {said}");
            for behind in ["a/b", "a=b", r"a\b", "to=", "abc"] {
                assert!(!said.contains(behind), "{said}");
            }
        }
    }

    #[test]
    fn an_email_has_encryption_and_addresses() {
        let file = |more: &str| {
            format!(
                "address: http://h\npeople: [{{name: A}}]\nother_ways:\n  - name: m\n    type: \
                 email\n    server: s\n    from: a@example.org\n{more}"
            )
        };
        let wrong = [
            ("    to: nobody", 8, "no e-mail address"),
            (
                "    to: b@example.org\n    encryption: none",
                9,
                "not `tls`",
            ),
            ("    to: b@example.org\n    port: 70000", 9, "no port"),
            ("", 4, "`to` is missing"),
        ];
        for (more, line, expected) in wrong {
            let problems = Settings::from_text(&file(more)).err().unwrap_or_default();
            assert_eq!(problems.len(), 1, "{}", text(&problems));
            assert_eq!(problems[0].line, line, "{}", text(&problems));
            assert!(problems[0].text.contains(expected), "{}", text(&problems));
        }
        let settings =
            Settings::from_text(&file("    to: b@example.org\n    encryption: starttls"));
        let port = settings.map(|settings| match settings.ways[0].kind {
            Kind::Email { port, .. } => port,
            _ => 0,
        });
        assert_eq!(port, Ok(587));
    }

    #[test]
    fn a_password_belongs_to_a_way() -> Result<(), String> {
        let mut settings = Settings::from_text(WHOLE).map_err(|it| text(&it))?;
        for (secrets, line, expected) in [
            ("", 1, "`zoe_mail` is missing"),
            ("zoe_mail: x\nbart: y", 2, "no `bart`"),
            ("zoe_mail:", 1, "nothing behind"),
            ("- x", 1, "the name of a way"),
        ] {
            let mut settings = settings.clone();
            let problems = settings.take_secrets(secrets).err().unwrap_or_default();
            assert_eq!(problems[0].line, line, "{secrets}");
            assert!(problems[0].text.contains(expected), "{}", problems[0]);
        }
        assert!(settings.take_secrets("zoe_mail: x\ncabin: tk_y").is_ok());
        Ok(())
    }
}
