// SPDX-License-Identifier: Apache-2.0
//! What can go wrong, as sentences for the person at the hub.

use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// What is wrong with the copies of a home, in a word. The sentence is in one
/// language and has names of files in it; a page has words of its own for each of
/// these, and a rule goes by them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Kind {
    /// Nobody has said yet where they go.
    NoPlace,
    /// The stick or the drive for them is not there.
    NotThere,
    /// There is no room for another one.
    NoRoom,
    /// The home may not write there.
    NotAllowed,
    /// What was read again was not what was written.
    WornOut,
    /// The last one lacks something.
    Incomplete,
    /// One has been in the making for too long.
    TooLong,
    /// Anything else, for which one has to read the sentence.
    #[default]
    Other,
}

/// Why there is no copy, or no home from one. Each is a sentence that says what
/// is wrong and what to do about it.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BackupError {
    #[error(
        "nobody has said yet where the copies of your home go — plug in a USB stick and say \
         `sudo cave-home backup <folder of the stick>`"
    )]
    NoPlaceChosen,

    #[error("there is no home in `{}` ({reason}) — say where it is with `--data-dir`", folder.display())]
    NoHome { folder: PathBuf, reason: io::Error },

    /// The folder is not there, or it is there without what it had when it was
    /// chosen: the stick or the drive that belongs in it is missing.
    #[error(
        "the place for the copies of your home, `{}`, is not there: plug the stick in, or \
         connect the drive again",
        folder.display()
    )]
    NotThere { folder: PathBuf },

    #[error(
        "`{}` has the copies of another home — choose another folder, so that neither home \
         removes the copies of the other",
        folder.display()
    )]
    OtherHome { folder: PathBuf },

    #[error(
        "`{}` is in the folder of your home itself, and would be lost together with it — choose a \
         folder on a USB stick or on another computer",
        folder.display()
    )]
    InsideHome { folder: PathBuf },

    #[error("there is no room left in `{}` — make some, or use a larger disk", folder.display())]
    Full { folder: PathBuf },

    /// There would be room without an old copy, which nobody removes before
    /// there is a new one.
    #[error(
        "there is no room left in `{}` for a new copy of your home — delete the oldest one there, \
         `{oldest}`, or have fewer kept: `cave-home backup keep 3 2 1` keeps those of the last 3 \
         days, 2 weeks and 1 month",
        folder.display()
    )]
    FullOfCopies { folder: PathBuf, oldest: String },

    #[error(
        "the disk with `{}` cannot hold a file as large as the copy of your home — format it with \
         exFAT or ext4 instead of FAT32, or use another one",
        folder.display()
    )]
    TooLarge { folder: PathBuf },

    /// Something else about the place for the copies.
    #[error(
        "`{}` cannot be used for the copies of your home ({reason}) — check that it is plugged in \
         and that cave-home may write there",
        folder.display()
    )]
    Place { folder: PathBuf, reason: io::Error },

    /// What was read again is not what was written.
    #[error(
        "the copy of your home was damaged while it was written to `{}` — the stick or the drive \
         may be worn out: try another one",
        folder.display()
    )]
    NotAsWritten { folder: PathBuf },

    #[error(
        "`{}` in the folder of your home cannot be read ({reason}), so no copy was made — make it \
         readable for cave-home",
        path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },

    #[error(
        "`{}` in the folder of your home changes all the time, so no copy of it could be made — \
         your home tries again later",
        path.display()
    )]
    Restless { path: PathBuf },

    /// A [`Part`](crate::Part) could not copy its files.
    #[error("no copy could be made of {part} ({reason})")]
    Part { part: String, reason: String },

    #[error("another copy of your home is being made at this moment — wait until it is done")]
    Busy,

    /// Somebody has asked for the end of it, because the home stops.
    #[error("the copy of your home was not finished, because your home stops")]
    Stopped,

    #[error(
        "what your home knows about its copies, `{}`, is damaged — delete the file and choose the \
         place for the copies again",
        path.display()
    )]
    DamagedSettings { path: PathBuf },

    #[error(
        "what your home knows about its copies, `{}`, was written by a newer cave-home — install \
         that one again",
        path.display()
    )]
    NewerSettings { path: PathBuf },

    /// A file of the home about its copies could not be read or written.
    #[error("`{}` cannot be used ({reason}) — make it usable for cave-home", path.display())]
    Settings { path: PathBuf, reason: io::Error },

    // From here on: a copy that is read.
    #[error("the copy `{}` cannot be read ({reason})", file.display())]
    Copy { file: PathBuf, reason: io::Error },

    #[error("`{}` is not a copy of a home — choose a file that ends with `.age`", file.display())]
    NotACopy { file: PathBuf },

    #[error(
        "this is not the key for this copy — if there was a new key once, an older copy needs the \
         older one"
    )]
    WrongKey,

    #[error(
        "this is not a whole key — it begins with AGE-SECRET-KEY-1; compare it with your paper, \
         letter by letter"
    )]
    Mistyped,

    #[error(
        "the copy `{}` is not whole or was changed, and nothing was restored from it — take \
         another one",
        file.display()
    )]
    Damaged { file: PathBuf },

    #[error(
        "the copy `{}` was made by cave-home {theirs}, and this is {ours} — install at least that \
         version first",
        file.display()
    )]
    Newer {
        file: PathBuf,
        theirs: String,
        ours: String,
    },

    // From here on: a home that is restored.
    #[error(
        "there is a home in `{}` already, and it was left as it is — add `--replace` to put the \
         copy in its place; the home that is there is kept next to it",
        folder.display()
    )]
    NotEmpty { folder: PathBuf },

    #[error(
        "your home runs with the folder `{}` — stop it first, and then try again",
        folder.display()
    )]
    Running { folder: PathBuf },

    /// The folder in which the home is to be put together was made by somebody
    /// else, or others may write in it.
    #[error(
        "`{}` is in the way, and it was not made by this command — look what it is, move it away, \
         and try again",
        folder.display()
    )]
    NotOurs { folder: PathBuf },

    #[error(
        "`{0}` is a disk of its own, and a home can only be put in the place of a folder — \
         restore it to `{0}/home`, and start your home with `--data-dir {0}/home`",
        folder.display()
    )]
    OwnDisk { folder: PathBuf },

    /// The file system does not know how two folders change places.
    #[error(
        "the disk with `{0}` cannot put one home in the place of another — move the home that is \
         there away, with `mv {0} {0}.old`, and say the command again without `--replace`",
        folder.display()
    )]
    NoExchange { folder: PathBuf },

    #[error(
        "your home could not be restored to `{}` ({reason}), and what was there is as it was",
        folder.display()
    )]
    Restore { folder: PathBuf, reason: io::Error },
}

impl BackupError {
    /// What is wrong, in a word.
    #[must_use]
    pub fn kind(&self) -> Kind {
        match self {
            Self::NoPlaceChosen => Kind::NoPlace,
            Self::NotThere { .. } => Kind::NotThere,
            Self::Full { .. } | Self::FullOfCopies { .. } => Kind::NoRoom,
            Self::Place { reason, .. } if is_forbidden(reason) => Kind::NotAllowed,
            Self::NotAsWritten { .. } => Kind::WornOut,
            _ => Kind::Other,
        }
    }

    /// What the operating system has said, if it was that.
    #[must_use]
    pub const fn reason(&self) -> Option<&io::Error> {
        match self {
            Self::NoHome { reason, .. }
            | Self::Place { reason, .. }
            | Self::Unreadable { reason, .. }
            | Self::Settings { reason, .. }
            | Self::Copy { reason, .. }
            | Self::Restore { reason, .. } => Some(reason),
            _ => None,
        }
    }

    /// What `reason` means for a copy that is written to `folder`.
    pub(crate) fn writing(folder: &Path, reason: io::Error) -> Self {
        let folder = folder.to_owned();
        match reason.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Self::Full { folder },
            ErrorKind::FileTooLarge => Self::TooLarge { folder },
            _ => Self::Place { folder, reason },
        }
    }

    /// What `reason` means for a home that is restored to `folder`.
    pub(crate) fn restoring(folder: &Path, reason: io::Error) -> Self {
        let folder = folder.to_owned();
        match reason.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Self::Full { folder },
            _ => Self::Restore { folder, reason },
        }
    }
}

/// Whether `reason` is that somebody may not write in a folder, or nobody.
fn is_forbidden(reason: &io::Error) -> bool {
    matches!(
        reason.kind(),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
    )
}
