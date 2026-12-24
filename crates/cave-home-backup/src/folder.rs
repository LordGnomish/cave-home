// SPDX-License-Identifier: Apache-2.0
//! The data folder, with files of parts that nobody here knows.
//!
//! # Files that belong together
//!
//! A part of the home may move something from one file to another: the history
//! writes what is in its log to a sorted file, and then removes the log. A copy
//! that had the log after that and the sorted files before it would have a hole.
//! So each folder is copied until all of it fits together. After each round the
//! folder is looked at again, and what is other than in the copy is copied once
//! more. That ends when
//!
//! - nothing is other than in the copy: then the folder was that when the last
//!   look at it began; or
//! - the round had only one file to copy, and nothing else is other now: then
//!   the folder was that when this file was read, because nothing else has
//!   changed from the look before the round to the one after it. This is how a
//!   log ends that is written every moment.
//!
//! When something has gone there is one more round at least.
//!
//! For the folders in [`TOGETHER`], and for one with the traces of a database in
//! it, nothing else is good enough. The files of the others are written by parts
//! that do not know of each other. After [`ROUNDS`] rounds each of them being
//! good for itself is enough.

use crate::BackupError;
use crate::copying::Copying;
use crate::steady::{Source, Stamp};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// The folders whose files have to fit together.
const TOGETHER: [&str; 1] = ["history"];

/// The ends of the names next to a database of `SQLite`
/// (<https://www.sqlite.org/tempfiles.html>).
const OF_A_DATABASE: [&[u8]; 2] = [b"-wal", b"-journal"];

/// How often a folder is copied whose files need not fit together.
const ROUNDS: u32 = 4;

/// How often one is copied whose files have to.
const MOST_ROUNDS: u32 = 200;

/// How often one file is read that changes meanwhile.
const TRIES: u32 = 200;

/// The file that says that a folder can be made again
/// (<https://bford.info/cachedir/>), and how it begins.
const CACHE: &str = "CACHEDIR.TAG";
const CACHE_BEGINS: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// Everything in `root` except `without`.
pub struct Files<'a> {
    pub root: &'a Path,
    /// Paths in `root`.
    pub without: &'a [PathBuf],
    /// The device and the number of the folder with the copies: a link may lead
    /// there, and no copy is to have the others in it.
    pub copies: (u64, u64),
}

/// What is in a folder, by its path in the data folder.
type Found = BTreeMap<PathBuf, Stamp>;

/// What a look at a folder has seen.
#[derive(Default)]
struct Seen {
    found: Found,
    /// The links in it that lead nowhere.
    nowhere: Vec<PathBuf>,
}

impl Files<'_> {
    pub fn copy(&self, into: &mut Copying<'_>) -> Result<(), BackupError> {
        // The files that are in no folder, and each folder with all that is in
        // it, are copied one after the other.
        let mut groups = vec![Group::Loose];
        for (path, stamp) in self.children(Path::new(""))?.found {
            if stamp.is_folder {
                groups.push(Group::Folder(path));
            }
        }
        groups.iter().try_for_each(|group| self.group(group, into))
    }

    fn group(&self, group: &Group, into: &mut Copying<'_>) -> Result<(), BackupError> {
        // What is in the copy. `None` for a file that may have changed right
        // after it was read.
        let mut copied: BTreeMap<PathBuf, Option<Stamp>> = BTreeMap::new();
        let mut last: Vec<PathBuf> = Vec::new();
        for round in 0.. {
            let Seen { found, nowhere } = self.look(group)?;
            let before = copied.len();
            copied.retain(|path, _| {
                let is_there = found.contains_key(path);
                if !is_there {
                    into.take_out(path);
                }
                is_there
            });
            // What has replaced it may have come during this look, unseen.
            let has_gone = copied.len() < before;
            let is_other = |(path, stamp): &(&PathBuf, &Stamp)| {
                copied.get(*path).copied().flatten() != Some(**stamp)
            };
            let other: Vec<_> = found.iter().filter(is_other).collect();
            let paths: Vec<_> = other.iter().map(|(path, _)| path.as_path()).collect();
            if round > 0 && fits(has_gone, &paths, &last) {
                into.leave_out(nowhere);
                return Ok(());
            }
            let has_to_fit = group.has_to_fit(&found);
            if round >= if has_to_fit { MOST_ROUNDS } else { ROUNDS } {
                if !has_to_fit {
                    into.leave_out(nowhere);
                    return Ok(());
                }
                let path = other.first().map(|(path, _)| (*path).clone());
                return Err(BackupError::Restless {
                    path: path.unwrap_or_default(),
                });
            }
            last.clear();
            let mut has_vanished = false;
            for (path, stamp) in other {
                if stamp.is_folder {
                    into.folder(path, stamp.mode())?;
                    copied.insert(path.clone(), Some(*stamp));
                } else if let One::Copied(stamp) = self.file(path, into)? {
                    copied.insert(path.clone(), stamp);
                } else {
                    copied.remove(path);
                    has_vanished = true;
                    continue;
                }
                last.push(path.clone());
            }
            if has_vanished {
                last.clear();
            }
        }
        Ok(())
    }

    /// Copy one file.
    fn file(&self, path: &Path, into: &mut Copying<'_>) -> Result<One, BackupError> {
        let unreadable = |reason| BackupError::Unreadable {
            path: path.to_owned(),
            reason,
        };
        for attempt in 0..TRIES {
            let source = Source::open(&self.root.join(path)).map_err(unreadable)?;
            let Some(mut source) = source else {
                into.take_out(path);
                return Ok(One::Gone);
            };
            // Only what is steady gets into the archive, unless it is large.
            if source.is_steady().map_err(unreadable)?
                && into.add(path, &mut source)?.map_err(unreadable)?
            {
                return Ok(One::Copied(source.stamp()));
            }
            // Not in step with whoever writes it.
            thread::sleep(Duration::from_micros(u64::from(attempt % 7) * 370));
        }
        Err(BackupError::Restless {
            path: path.to_owned(),
        })
    }

    fn look(&self, group: &Group) -> Result<Seen, BackupError> {
        match group {
            Group::Loose => {
                let mut seen = self.children(Path::new(""))?;
                seen.found.retain(|_, stamp| !stamp.is_folder);
                Ok(seen)
            }
            Group::Folder(path) => {
                let mut seen = Seen::default();
                let root = fs::metadata(self.root);
                let root = root.map_err(|reason| unreadable(Path::new(""), reason))?;
                let mut above = vec![(root.dev(), root.ino()), self.copies];
                self.below(path, &mut above, &mut seen)?;
                Ok(seen)
            }
        }
    }

    /// Add the folder at `path` and all that is in it to `found`. `above` are
    /// the folders it is in, to which a link may lead back, and that with the
    /// copies.
    fn below(
        &self,
        path: &Path,
        above: &mut Vec<(u64, u64)>,
        seen: &mut Seen,
    ) -> Result<(), BackupError> {
        let whole = self.root.join(path);
        let about = match fs::metadata(&whole) {
            Ok(about) if about.is_dir() => about,
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(reason) => return Err(unreadable(path, reason)),
        };
        let this = (about.dev(), about.ino());
        if above.contains(&this) || is_cache(&whole) {
            return Ok(());
        }
        seen.found.insert(path.to_owned(), Stamp::of(&about));
        above.push(this);
        let children = self.children(path)?;
        seen.nowhere.extend(children.nowhere);
        for (path, stamp) in children.found {
            if stamp.is_folder {
                self.below(&path, above, seen)?;
            } else {
                seen.found.insert(path, stamp);
            }
        }
        above.pop();
        Ok(())
    }

    /// The files and folders right in the folder `path` that belong in a copy.
    /// Links are followed; one that leads nowhere is left out and remembered.
    /// Everything that is no file and no folder is not needed.
    fn children(&self, path: &Path) -> Result<Seen, BackupError> {
        let mut seen = Seen::default();
        let entries = match fs::read_dir(self.root.join(path)) {
            Ok(entries) => entries,
            Err(error) if is_gone(&error) && path != Path::new("") => return Ok(seen),
            Err(reason) => return Err(unreadable(path, reason)),
        };
        for entry in entries {
            let entry = entry.map_err(|reason| unreadable(path, reason))?;
            let name = path.join(entry.file_name());
            if self.is_left_out(&name) {
                continue;
            }
            let about = match fs::metadata(entry.path()) {
                Ok(about) => about,
                Err(error) if is_gone(&error) => {
                    // The link itself is still there.
                    if fs::symlink_metadata(entry.path()).is_ok_and(|link| link.is_symlink()) {
                        seen.nowhere.push(name);
                    }
                    continue;
                }
                Err(reason) => return Err(unreadable(&name, reason)),
            };
            if about.is_file() || about.is_dir() {
                seen.found.insert(name, Stamp::of(&about));
            }
        }
        Ok(seen)
    }

    fn is_left_out(&self, path: &Path) -> bool {
        let name = path.file_name().map_or(&b""[..], OsStr::as_bytes);
        // What the parts of the home have not finished writing.
        let is_unfinished = name.starts_with(b".") && name.ends_with(b".unfinished")
            || path.starts_with("history") && name.starts_with(b"unfinished-");
        is_unfinished || self.without.iter().any(|without| without == path)
    }
}

/// Whether a copy is the folder at one moment, after a look at it: whether
/// something in the copy `has_gone`, what is `other` than in the copy, and what
/// was copied `last`, since the look before. The beginning of this file says
/// why.
fn fits(has_gone: bool, other: &[&Path], last: &[PathBuf]) -> bool {
    let is_only_the_last = || matches!((other, last), ([other], [last]) if other == last);
    !has_gone && (other.is_empty() || is_only_the_last())
}

/// What has become of one file.
enum One {
    /// It is in the copy. What it was then is not known if it may have changed
    /// right after it was read.
    Copied(Option<Stamp>),
    Gone,
}

/// What is copied in one go.
enum Group {
    /// The files right in the data folder.
    Loose,
    Folder(PathBuf),
}

impl Group {
    fn has_to_fit(&self, found: &Found) -> bool {
        let is_known = match self {
            Self::Loose => false,
            Self::Folder(path) => TOGETHER.iter().any(|name| path == Path::new(name)),
        };
        is_known
            || found.keys().any(|path| {
                let name = path.as_os_str().as_bytes();
                OF_A_DATABASE.iter().any(|end| name.ends_with(end))
            })
    }
}

fn unreadable(path: &Path, reason: io::Error) -> BackupError {
    BackupError::Unreadable {
        path: path.to_owned(),
        reason,
    }
}

/// Somebody has removed it, or a link leads nowhere, or round in a circle.
fn is_gone(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
        || error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
}

/// Whether the folder at `path` says that it can be made again.
fn is_cache(path: &Path) -> bool {
    let read = Source::open(&path.join(CACHE)).and_then(|file| {
        let mut begins = Vec::new();
        if let Some(file) = file {
            io::Read::read_to_end(&mut io::Read::take(file, 43), &mut begins)?;
        }
        Ok(begins)
    });
    read.is_ok_and(|begins| begins == CACHE_BEGINS)
}

#[cfg(test)]
mod tests {
    use super::{Found, Group, fits};
    use crate::steady::Stamp;
    use std::path::{Path, PathBuf};

    /// The history says so by its name, a database by what is next to it.
    #[test]
    fn some_folders_have_to_fit_together() -> std::io::Result<()> {
        let stamp = Stamp::of(&std::fs::metadata("/dev/null")?);
        for (folder, file, expected) in [
            ("history", "history/log-1", true),
            ("messages", "messages/messages", false),
            ("things", "things/things.db-wal", true),
            ("things", "things/deep/things.db-journal", true),
            ("things", "things/journal", false),
        ] {
            let group = Group::Folder(folder.into());
            let found = Found::from([(file.into(), stamp)]);
            assert_eq!(group.has_to_fit(&found), expected, "{file}");
        }
        let beside = Found::from([("things.db-wal".into(), stamp)]);
        assert!(Group::Loose.has_to_fit(&beside));
        assert!(!Group::Loose.has_to_fit(&Found::new()));
        Ok(())
    }

    #[test]
    fn a_folder_fits_when_nothing_or_only_the_last_file_is_other() {
        for (has_gone, other, last, expected) in [
            (false, &[][..], &["a", "b"][..], true),
            (false, &[], &[], true),
            // A log that is written all the time.
            (false, &["log"], &["log"], true),
            // Nobody knows which of the two was first.
            (false, &["log"], &["log", "a"], false),
            // Something else has changed since.
            (false, &["a"], &["log"], false),
            (false, &["a"], &[], false),
            (false, &["a", "log"], &["log"], false),
            // What has replaced it may have come unseen.
            (true, &[], &["log"], false),
            (true, &["log"], &["log"], false),
        ] {
            let paths: Vec<&Path> = other.iter().map(Path::new).collect();
            let copied: Vec<PathBuf> = last.iter().map(PathBuf::from).collect();
            let found = fits(has_gone, &paths, &copied);
            assert_eq!(found, expected, "{has_gone} {other:?} {last:?}");
        }
    }
}
