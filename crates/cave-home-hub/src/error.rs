// SPDX-License-Identifier: Apache-2.0
//! What can go wrong: for the person at the hub ([`HomeError`]), and for the
//! parts of the program that use the home ([`Refused`]).

use std::io;
use std::path::PathBuf;
use thiserror::Error;

/// Why a home does not start, or has not kept everything when it stopped.
/// The sentences are for the person at the hub (Charter §6.3).
#[derive(Debug, Error)]
pub enum HomeError {
    /// The data folder cannot be created, or no file can be created in it.
    #[error(
        "the data folder `{}` cannot be written ({reason}) — make it writable for cave-home, or \
         choose another one",
        folder.display()
    )]
    Folder { folder: PathBuf, reason: io::Error },
    /// Somebody has the data folder already ([`DataFolder`](crate::DataFolder)).
    #[error(
        "another cave-home is running with the data folder `{}` — stop that one first, or choose \
         another folder for this one",
        folder.display()
    )]
    InUse { folder: PathBuf },
    /// The file is there and cannot be read.
    #[error(
        "the names and rooms of your home in `{}` cannot be read ({reason}) — make the file \
         readable for cave-home",
        path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },
    /// The file does not hold what a home knows, or not all of it. Without it
    /// the entity ids are given anew, and those are what automations go by.
    #[error(
        "the names and rooms of your home in `{}` are damaged{}put a saved copy back, or delete \
         the file: your home then starts without the names and rooms you gave it, and your \
         automations may switch other devices until you have checked them",
        path.display(),
        line.map_or_else(|| " — ".to_owned(), |line| format!(" near line {line} — correct it there, "))
    )]
    Damaged {
        path: PathBuf,
        /// Where the reader of the file has stopped, `None` if that says nothing:
        /// the file has one line, or each of them can be read.
        line: Option<usize>,
    },
    /// The file was written by a version of the program that knows more.
    #[error(
        "the names and rooms of your home in `{}` were saved by a newer version of cave-home — \
         start that version, or put a copy from before it back",
        path.display()
    )]
    Newer { path: PathBuf },
    /// The operating system gave the home no thread to run on.
    #[error("this computer could not start your home ({0})")]
    NoThread(io::Error),
    /// The home has stopped, and what has changed last is not in the file.
    #[error(
        "the names and rooms of your home could not be saved in `{}` ({reason}) — what you \
         changed last is lost",
        path.display()
    )]
    NotSaved { path: PathBuf, reason: io::Error },
}

impl HomeError {
    /// `content` is what the file at `path` holds, and its reader has stopped with
    /// `error`.
    #[must_use]
    pub fn damaged(path: PathBuf, content: &[u8], error: &serde_json::Error) -> Self {
        Self::Damaged {
            path,
            line: has_lines(content).then(|| error.line()),
        }
    }
}

/// Whether there is something in more than one line of `content`.
fn has_lines(content: &[u8]) -> bool {
    let mut lines = content.split(|byte| *byte == b'\n');
    lines.any(|line| !line.is_empty()) && lines.any(|line| !line.is_empty())
}

/// Why the home has not done what a part of the program asked for. Nothing
/// has changed then.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refused {
    /// Nothing changes in a home that has stopped.
    #[error("the home has stopped")]
    Stopped,
    /// No adapter speaks for this entity: it does not exist, or it is one
    /// from before the last start that has not been added again.
    #[error("`{0}` has not been added since the home started")]
    NotAdded(String),
    /// Somebody has removed the entity since its adapter has added it. What has
    /// its id now, if anything has, is something else.
    #[error("the entity `{0}` has been removed from the home")]
    Removed(String),
    #[error("there is no entity `{0}`")]
    NoEntity(String),
    #[error("there is no device `{0}`")]
    NoDevice(String),
    #[error("there is no room `{0}`")]
    NoRoom(String),
    #[error("`{0}` is no domain: small letters, digits and `_`")]
    Domain(String),
    #[error("an entity needs a platform and a unique id")]
    EntityWithoutIdentity,
    #[error("a device needs an identifier or a connection")]
    DeviceWithoutIdentity,
    /// The id of a room is made of the letters and the digits in its name, so
    /// there has to be one.
    #[error("a room needs a name with a letter or a digit in it")]
    RoomWithoutName,
    #[error("there is a room with the name `{0}` already")]
    RoomExists(String),
    /// Nothing tells the automations of a home yet that it starts or stops.
    #[error("nothing in the home starts an automation by `{0}` yet")]
    Trigger(&'static str),
    #[error("the automation cannot be used: {0}")]
    Automation(String),
    /// Nobody else can offer a service under this name.
    #[error("`{0}` is a service of the home itself")]
    OwnService(String),
}
