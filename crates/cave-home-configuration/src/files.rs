// SPDX-License-Identifier: Apache-2.0
//! The files of a home: which ones there are, who can get at them, and what is
//! in those that are asked for.

use crate::nearest::nearest;
use crate::node::{Field, Node, Origin, Value};
use crate::problem::{FileName, Place, Problem, did_you_mean, one_of, shown};
use crate::yaml::{self, Kind};
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// The name of the file with the secrets of a folder.
pub const SECRETS: &str = "secrets.yaml";

/// The longest file that is read, in bytes: as much as the reader of rules
/// takes.
pub const MAX_BYTES: usize = 1024 * 1024;

/// How many files can include one another in a row, and how many blocks can
/// stand inside one another.
pub const MAX_DEPTH: usize = 64;

/// A file that has been read, and who else on this computer gets at it, as far
/// as the file and the folder it is in say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeFile {
    /// Its name as it is in the messages: from the folder of the home on.
    pub name: String,
    pub path: PathBuf,
    /// Whether somebody who is neither its owner nor root can read it.
    pub others_can_read: bool,
    /// Whether they can write into it, or put another one in its place.
    pub others_can_change: bool,
}

impl HomeFile {
    /// Looks at the file at `path`, which has the name `name`, without reading
    /// it.
    ///
    /// # Errors
    /// There is no such file, or the system does not say anything about it.
    pub fn look(name: &str, path: &Path) -> io::Result<Self> {
        let found = fs::metadata(path)?;
        Ok(Self::of(name.to_owned(), path, &found))
    }

    fn of(name: String, path: &Path, found: &Metadata) -> Self {
        let folder = path.parent().and_then(|folder| fs::metadata(folder).ok());
        let (others_can_read, others_can_change) = others(found, folder.as_ref());
        Self {
            name,
            path: path.to_owned(),
            others_can_read,
            others_can_change,
        }
    }
}

/// What is in a file that is included.
pub struct Content {
    pub text: String,
    /// `None` if there is a problem that says why.
    pub node: Option<Node>,
    pub problems: Vec<Problem>,
    /// Whether it is a file by itself: it includes nothing, asks for no secret
    /// and takes over no block.
    pub is_plain: bool,
}

/// Why there is nothing from a file.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Missing,
    Folder,
    /// It is neither a file nor a folder.
    NoFile,
    Closed,
    Unreadable(String),
    /// It is being read at this moment.
    Itself,
    TooDeep,
}

/// The secrets of one folder: their names and what they are, or what is wrong
/// with the file.
type Secrets = Result<Vec<Field>, Vec<Problem>>;

/// The files of one home while they are read.
pub struct Files {
    home: PathBuf,
    /// Every file that has been read, in this order.
    pub opened: Vec<HomeFile>,
    /// What the files count that have been read, and what they repeat.
    pub size: usize,
    /// Those that have been read to the end, by their real place.
    done: HashMap<PathBuf, Arc<Content>>,
    /// Those that are being read: each includes the next one.
    open: Vec<PathBuf>,
    /// By folder. `None` is a folder without the file.
    secrets: HashMap<PathBuf, Option<Secrets>>,
    /// The variables of the environment that somebody has asked for: their
    /// names, and what is in them.
    pub variables: Vec<(String, String)>,
}

impl Files {
    pub fn new(home: &Path) -> Self {
        Self {
            home: without_detours(home),
            opened: Vec::new(),
            size: 0,
            done: HashMap::new(),
            open: Vec::new(),
            secrets: HashMap::new(),
            variables: Vec::new(),
        }
    }

    /// What a person calls the file or folder at `path`.
    pub fn name_of(&self, path: &Path) -> String {
        let path = without_detours(path);
        let name = path.strip_prefix(&self.home).unwrap_or(&path);
        name.display().to_string()
    }

    /// All secrets that have been read, with every text in them.
    pub fn secrets(&self) -> Vec<(String, String)> {
        let mut secrets = Vec::new();
        for fields in self.secrets.values().flatten().flatten() {
            for field in fields {
                texts_in(&field.value, &mut |text| {
                    secrets.push((field.name.clone(), text.to_owned()));
                });
            }
        }
        secrets
    }

    /// The text of the file at `path`, and the name it has from now on.
    fn open(&mut self, path: &Path) -> Result<(Arc<FileName>, Result<String, Problem>), Failure> {
        let unreadable = |error: io::Error| match error.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory => Failure::Missing,
            ErrorKind::PermissionDenied => Failure::Closed,
            _ => Failure::Unreadable(error.to_string()),
        };
        // Looked at before it is opened: opening something that is no file, a
        // named pipe say, might wait for ever.
        let found = fs::metadata(path).map_err(unreadable)?;
        if found.is_dir() {
            return Err(Failure::Folder);
        }
        if !found.is_file() {
            return Err(Failure::NoFile);
        }
        let mut content = Vec::new();
        let most = MAX_BYTES as u64 + 1;
        File::open(path)
            .and_then(|file| file.take(most).read_to_end(&mut content))
            .map_err(unreadable)?;
        let name = Arc::new(FileName {
            name: self.name_of(path),
            number: self.opened.len(),
        });
        let opened = HomeFile::of(name.name.clone(), path, &found);
        self.opened.push(opened);
        self.size += content.len();
        let text = text_of(content).map_err(|(line, what)| {
            let file = name.clone();
            let place = Place {
                file,
                line,
                column: 0,
            };
            Problem::new(&place, what)
        });
        Ok((name, text))
    }

    /// `configuration.yaml` itself, at `path`.
    pub fn home(&mut self, path: &Path) -> Result<yaml::Read, Failure> {
        let (name, text) = self.open(path)?;
        if let Ok(place) = fs::canonicalize(path) {
            self.open.push(place);
        }
        let read = match text {
            Ok(text) => yaml::read(self, &name, path, &text, Kind::Home),
            Err(problem) => yaml::Read::failed(problem),
        };
        self.open.clear();
        Ok(read)
    }

    /// What is in the file at `path`. It is read once, however often it is
    /// asked for.
    pub fn content(&mut self, path: &Path) -> Result<Arc<Content>, Failure> {
        // Two names can lead to one file.
        let place = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        if let Some(content) = self.done.get(&place) {
            return Ok(content.clone());
        }
        if self.open.contains(&place) {
            return Err(Failure::Itself);
        }
        if self.open.len() == MAX_DEPTH {
            return Err(Failure::TooDeep);
        }
        let (name, text) = self.open(path)?;
        let before = self.size;
        self.open.push(place.clone());
        let (text, read) = match text {
            Ok(text) => {
                let read = yaml::read(self, &name, path, &text, Kind::Part);
                (text, read)
            }
            Err(problem) => (String::new(), yaml::Read::failed(problem)),
        };
        self.open.pop();
        let node = read.node.filter(|_| read.problems.is_empty());
        if node.is_none() {
            // Nothing of it is kept.
            self.size = before;
        }
        let content = Arc::new(Content {
            text,
            node,
            problems: read.problems,
            is_plain: read.is_plain,
        });
        self.done.insert(place, content.clone());
        Ok(content)
    }

    /// The secret `name` for the file at `asking`: the one in the folder of
    /// that file, or else the nearest one further up to the folder of the home.
    ///
    /// The error is what to tell, at `place`, where the file asks for it.
    pub fn secret(
        &mut self,
        asking: &Path,
        place: &Place,
        name: &str,
    ) -> Result<Node, Vec<Problem>> {
        let told = |what: String| vec![Problem::new(place, what)];
        let asking = without_detours(asking);
        if !asking.starts_with(&self.home) {
            let what = "a secret can only be asked for by a file in the folder of your home";
            return Err(told(what.to_owned()));
        }
        let folders = asking.ancestors().skip(1);
        let folders = folders.take_while(|folder| folder.starts_with(&self.home));
        let folders: Vec<PathBuf> = folders.map(Path::to_owned).collect();
        let mut others = Vec::new();
        let mut looked_in = Vec::new();
        for folder in folders {
            let file = self.name_of(&folder.join(SECRETS));
            if !self.secrets.contains_key(&folder) {
                let found = self.secrets_in(&folder).map_err(|why| {
                    let what = why.of(&file);
                    told(what)
                })?;
                self.secrets.insert(folder.clone(), found);
            }
            let fields = match self.secrets.get(&folder) {
                None | Some(None) => continue,
                Some(Some(Err(problems))) => return Err(problems.clone()),
                Some(Some(Ok(fields))) => fields,
            };
            if let Some(field) = fields.iter().find(|field| field.name == name) {
                if matches!(field.value.value, Value::Nothing) {
                    return Err(told(format!(
                        "there is nothing behind the secret `{}` in `{file}`",
                        shown(name)
                    )));
                }
                let origin = Arc::new(Origin::Secret(name.to_owned()));
                return Ok(field.value.hidden(place, &origin));
            }
            others.extend(fields.iter().map(|field| field.name.clone()));
            looked_in.push(file);
        }
        let name = shown(name);
        if looked_in.is_empty() {
            return Err(told(format!(
                "there is no secret `{name}`; it belongs into the file `{SECRETS}` next to this \
                 one, as `{name}: \"…\"`"
            )));
        }
        let near = nearest(&name, others.iter().map(String::as_str));
        Err(told(format!(
            "there is no secret `{name}` in {}{}",
            one_of(&looked_in),
            did_you_mean(near)
        )))
    }

    fn secrets_in(&mut self, folder: &Path) -> Result<Option<Secrets>, Failure> {
        let path = folder.join(SECRETS);
        let (name, text) = match self.open(&path) {
            Ok(opened) => opened,
            Err(Failure::Missing) => return Ok(None),
            Err(why) => return Err(why),
        };
        let read = match text {
            Ok(text) => yaml::read(self, &name, &path, &text, Kind::Secrets),
            Err(problem) => yaml::Read::failed(problem),
        };
        if !read.problems.is_empty() {
            return Ok(Some(Err(read.problems)));
        }
        Ok(Some(match read.node.map(|node| (node.place, node.value)) {
            None | Some((_, Value::Nothing)) => Ok(Vec::new()),
            Some((_, Value::Fields(fields))) => Ok(fields),
            Some((place, _)) => Err(vec![Problem::new(
                &place,
                "this file has to have a line for each secret, with its name, a colon and what it \
                 is, as in `wifi: \"…\"`",
            )]),
        }))
    }
}

impl Failure {
    /// The sentence about the file `name`, where somebody asks for it.
    pub fn of(&self, name: &str) -> String {
        let name = shown(name);
        match self {
            Self::Missing => format!("there is no file `{name}`"),
            Self::Folder => format!("`{name}` is a folder, and not a file"),
            Self::NoFile => format!("`{name}` is not a file"),
            Self::Closed => format!("`{name}` is closed to the user your home runs as"),
            Self::Unreadable(why) => format!("`{name}` cannot be read ({why})"),
            Self::Itself => format!("`{name}` would include itself"),
            Self::TooDeep => {
                format!("too many files include one another here; up to {MAX_DEPTH} are read")
            }
        }
    }

    /// The sentence about a file that a home always has under this name.
    pub fn of_the_home(&self) -> String {
        match self {
            Self::Closed => "this file is closed to the user your home runs as".to_owned(),
            Self::Unreadable(why) => format!("this file cannot be read ({why})"),
            _ => "this is not a file — move it away, and write a file with this name".to_owned(),
        }
    }
}

/// `content` as a text, or the line of the first thing that is none and what
/// to do.
fn text_of(content: Vec<u8>) -> Result<String, (usize, String)> {
    if content.len() > MAX_BYTES {
        let what = format!("this is too much text; up to {MAX_BYTES} bytes are read");
        return Err((0, what));
    }
    String::from_utf8(content).map_err(|error| {
        let readable = &error.as_bytes()[..error.utf8_error().valid_up_to()];
        let line = readable.split(|byte| *byte == b'\n').count();
        let what = "this text is not in UTF-8 — open the file in an editor and save it with the \
                    encoding UTF-8";
        (line, what.to_owned())
    })
}

/// Whether others can read a file, and whether they can change it. A group and
/// everybody else are the others, and each of them needs to get into the folder.
fn others(file: &Metadata, folder: Option<&Metadata>) -> (bool, bool) {
    const READ: u32 = 4;
    const WRITE: u32 = 2;
    const ENTER: u32 = 1;
    /// In a folder with this bit only the owner of a file can replace it.
    const STICKY: u32 = 0o1000;
    let Some(folder) = folder else {
        return (true, true);
    };
    let everybody_can_replace = folder.mode() & STICKY == 0;
    let of_group_and_others = |found: &Metadata| [found.mode() >> 3, found.mode()];
    let (files, folders) = (of_group_and_others(file), of_group_and_others(folder));
    let is_one_group = file.gid() == folder.gid();
    let (mut can_read, mut can_change) = (false, false);
    for (of_folder, folder) in folders.into_iter().enumerate() {
        for (of_file, file) in files.into_iter().enumerate() {
            // Somebody in a group that both have is in it for both.
            if (is_one_group && of_folder != of_file) || folder & ENTER == 0 {
                continue;
            }
            can_read |= file & READ != 0;
            can_change |= file & WRITE != 0;
        }
        let needed = ENTER | WRITE;
        can_change |= everybody_can_replace && folder & needed == needed;
    }
    (can_read, can_change)
}

/// The path without `.` and `..` in it, as far as that is possible without
/// asking the system.
fn without_detours(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if clean.file_name().is_some() => {
                clean.pop();
            }
            part => clean.push(part),
        }
    }
    clean
}

/// Every text in `node` that is not to be shown.
fn texts_in(node: &Node, found: &mut impl FnMut(&str)) {
    match &node.value {
        Value::Nothing => {}
        Value::Text { text, .. } => found(text),
        Value::List(items) => {
            for item in items {
                texts_in(item, found);
            }
        }
        Value::Fields(fields) => {
            for field in fields {
                if matches!(field.value.value, Value::Nothing) {
                    // `{word}`, a text without its quotes.
                    found(&field.name);
                }
                texts_in(&field.value, found);
            }
        }
    }
}
