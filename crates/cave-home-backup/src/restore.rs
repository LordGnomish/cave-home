// SPDX-License-Identifier: Apache-2.0
//! The way back: a home from a copy.
//!
//! The copy is unpacked into a folder next to the data folder, and looked at in
//! full there. Until then nothing of the home has been touched. Then the two
//! folders change places in one step of the file system
//! (`RENAME_EXCHANGE`, renameat2(2)), so that at every moment, also when the
//! power fails, there is the one home or the other, and each is whole.
//!
//! # What an interrupted attempt leaves
//!
//! A folder [`workshop`] next to the data folder. If its note says that the
//! folders have changed places, the home from before is in it. The next attempt
//! puts that aside, and removes everything else, and so does the next start of the
//! home ([`clear_up`]).

use crate::BackupError;
use crate::backup::open_itself;
use crate::contents::{Contents, Item};
use crate::held::Held;
use crate::key::RecoveryKey;
use crate::reading::{Failed, Sink, look_at, may_read, open, read};
use crate::settings::LOCK;
use cave_home_hub::{DataFolder, HomeError};
use jiff::Timestamp;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, DirBuilder, File, FileTimes, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

/// A home to be restored.
#[derive(Debug, Clone, Copy)]
pub struct Restore<'a> {
    /// The copy.
    pub file: &'a Path,
    pub key: &'a RecoveryKey,
    /// The data folder. It is made if it is missing.
    pub data_dir: &'a Path,
    /// Whether a home that is there may be replaced. It is kept next to the
    /// new one.
    pub replace: bool,
    /// The version of this program.
    pub program: &'a str,
}

/// A home that was restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// What is in it.
    pub contents: Contents,
    /// The data folder.
    pub folder: PathBuf,
    /// Where the home is now that was there before, if there was one.
    pub kept_aside: Option<PathBuf>,
    /// What did not work after the new home was in its place, as a sentence.
    pub warning: Option<String>,
    /// What an attempt before this one had left, if there was one.
    pub cleared: Option<Cleared>,
}

/// What an attempt to restore a home had left that was interrupted, and that is
/// cleared up now. It says so as a sentence without its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleared {
    /// Where the home is now that the attempt has replaced, if it came so far.
    pub kept_aside: Option<PathBuf>,
}

impl fmt::Display for Cleared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kept_aside {
            None => f.write_str(
                "an attempt to put your home back from a copy was interrupted, and the half that \
                 it has left is deleted",
            ),
            Some(aside) => write!(
                f,
                "an attempt to put your home back from a copy was interrupted when it was done: \
                 the home that was there before is in `{}` — delete it when everything works",
                aside.display()
            ),
        }
    }
}

/// Clear up what an interrupted attempt to restore the home in `data_dir` has left
/// next to it: half a new home is deleted, and the one from before is put aside. A
/// home does this when it starts.
///
/// # Errors
/// [`BackupError::Busy`]: somebody restores the home at this moment.
/// [`BackupError::NotOurs`]: another user has done it, root for example. And what
/// the disk says.
pub fn clear_up(data_dir: &Path) -> Result<Option<Cleared>, BackupError> {
    let to = To {
        data_dir,
        replace: false,
    };
    let target = Target::find(data_dir).map_err(|error| to.failed(error))?;
    if fs::symlink_metadata(workshop(&target)).is_err() {
        return Ok(None);
    }
    let workshop = Workshop::open(&target, to)?;
    workshop.close().map_err(|error| to.failed(error))?;
    Ok(workshop.cleared)
}

/// The folder in the workshop with the new home, and with the old one once
/// they have changed places.
const HOME: &str = "home";

/// The file in the workshop that says which folder the new home is.
const NOTE: &str = "ready.json";

/// What tells a folder from all others on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Note {
    device: u64,
    number: u64,
}

impl Note {
    fn of(folder: &Path) -> io::Result<Self> {
        let about = fs::metadata(folder)?;
        Ok(Self {
            device: about.dev(),
            number: about.ino(),
        })
    }
}

/// Look whether the copy `file` could be restored to `data_dir`, before anybody
/// is asked for its key. Nothing is changed.
///
/// # Errors
/// Those of [`Restore::run`] that need no key.
pub fn may_restore(file: &Path, data_dir: &Path, replace: bool) -> Result<(), BackupError> {
    look_at(file)?;
    To { data_dir, replace }.target().map(drop)
}

/// Where a home is to be restored.
#[derive(Clone, Copy)]
struct To<'a> {
    data_dir: &'a Path,
    replace: bool,
}

impl To<'_> {
    /// The data folder, held for this program if it is there, and whether there
    /// is nothing in it.
    fn target(self) -> Result<(Target, Option<Hold>, bool), BackupError> {
        let target = Target::find(self.data_dir).map_err(|error| self.failed(error))?;
        let held = match &target.about {
            Some(_) => Some(self.hold(&target)?),
            None => None,
        };
        let is_empty = target.is_empty().map_err(|error| self.failed(error))?;
        if !is_empty && !self.replace {
            return Err(BackupError::NotEmpty {
                folder: self.data_dir.to_owned(),
            });
        }
        Ok((target, held, is_empty))
    }

    fn failed(self, reason: io::Error) -> BackupError {
        // What the kernel says about a folder on which a disk is mounted.
        if reason.kind() == ErrorKind::ResourceBusy || reason.kind() == ErrorKind::CrossesDevices {
            return BackupError::OwnDisk {
                folder: self.data_dir.to_owned(),
            };
        }
        BackupError::restoring(self.data_dir, reason)
    }

    fn hold(self, target: &Target) -> Result<Hold, BackupError> {
        let folder = DataFolder::take(&target.path).map_err(|error| match error {
            HomeError::InUse { .. } => BackupError::Running {
                folder: self.data_dir.to_owned(),
            },
            error => self.failed(io::Error::other(error)),
        })?;
        let copying = match open_itself(&target.path.join(LOCK)) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((folder, None)),
            Err(error) => return Err(self.failed(error)),
        };
        let copying = Held::new(copying).map_err(|error| self.failed(error))?;
        let copying = copying.ok_or(BackupError::Busy)?;
        Ok((folder, Some(copying)))
    }
}

impl Restore<'_> {
    const fn to(&self) -> To<'_> {
        To {
            data_dir: self.data_dir,
            replace: self.replace,
        }
    }

    fn failed(&self, reason: io::Error) -> BackupError {
        self.to().failed(reason)
    }

    /// Restore the home: all of it, or nothing.
    ///
    /// # Errors
    /// There is nothing new in the data folder then, and what was there is as it
    /// was.
    pub fn run(&self) -> Result<Restored, BackupError> {
        let input = open(self.file)?;
        // Held to the end: no home starts meanwhile, and none is copied.
        let (target, _held, is_empty) = self.to().target()?;
        // Before the first change. A stick that fails here is asked once more below,
        // where its own error is said.
        let may = may_read(self.file, self.key, self.program);
        if let Err(error @ (BackupError::Newer { .. } | BackupError::WrongKey)) = may {
            return Err(error);
        }
        if target.about.is_none() {
            fs::create_dir_all(&target.parent).map_err(|error| self.failed(error))?;
        }
        let workshop = Workshop::open(&target, self.to())?;
        let contents = self.unpack(input, &workshop, &target).and_then(|contents| {
            let installed = workshop.install(&target, is_empty);
            installed.map_err(|error| match error.kind() {
                ErrorKind::InvalidInput | ErrorKind::Unsupported => BackupError::NoExchange {
                    folder: self.data_dir.to_owned(),
                },
                _ => self.failed(error),
            })?;
            Ok(contents)
        });
        let contents = match contents {
            Ok(contents) => contents,
            Err(error) => {
                // What is left of this goes with the next attempt otherwise.
                let _ = workshop.settle(&target).and_then(|_| workshop.close());
                return Err(error);
            }
        };
        // From here on the home is restored, whatever comes now.
        let (mut kept_aside, tidied) = match workshop.leave(&target, is_empty) {
            Ok(aside) => (aside, workshop.close()),
            Err(error) => (None, Err(error)),
        };
        let warning = tidied.err().map(|error| {
            let left = &workshop.path;
            let old = left.join(HOME);
            if !is_empty && kept_aside.is_none() && old.exists() {
                kept_aside = Some(old);
            }
            format!(
                "not everything could be tidied up ({error}): look at `{}`",
                left.display()
            )
        });
        Ok(Restored {
            contents,
            folder: target.path,
            kept_aside,
            warning,
            cleared: workshop.cleared,
        })
    }

    /// Unpack the copy in the workshop, and have it on the disk in full.
    fn unpack(
        &self,
        input: File,
        workshop: &Workshop,
        target: &Target,
    ) -> Result<Contents, BackupError> {
        let home = workshop.path.join(HOME);
        let made = DirBuilder::new().mode(0o700).create(&home);
        made.map_err(|error| self.failed(error))?;
        let mut sink = Unpacked { home: &home };
        let contents = read(input, self.file, self.key, self.program, &mut sink).map_err(
            |error| match error {
                Failed::Copy(error) => error,
                Failed::Sink(error) => self.failed(error),
            },
        )?;
        let finished = finish(&home, &contents.items, target);
        finished.map_err(|error| self.failed(error))?;
        Ok(contents)
    }
}

/// No home starts in the folder and none is copied for as long as this is there.
type Hold = (DataFolder, Option<Held>);

/// The data folder, where it really is: a link to it stays.
struct Target {
    path: PathBuf,
    parent: PathBuf,
    name: OsString,
    about: Option<fs::Metadata>,
}

impl Target {
    fn find(data_dir: &Path) -> io::Result<Self> {
        let data_dir = std::path::absolute(data_dir)?;
        let (path, about) = match fs::canonicalize(&data_dir) {
            Ok(path) => {
                let about = fs::metadata(&path)?;
                if !about.is_dir() {
                    return Err(ErrorKind::NotADirectory.into());
                }
                (path, Some(about))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (data_dir, None),
            Err(error) => return Err(error),
        };
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            // The root of everything is a disk of its own.
            return Err(ErrorKind::ResourceBusy.into());
        };
        let name = name.to_owned();
        let parent = match fs::canonicalize(parent) {
            // It is made when the home is restored.
            Err(error) if error.kind() == ErrorKind::NotFound => parent.to_owned(),
            parent => parent?,
        };
        if let Some(about) = &about {
            if about.dev() != fs::metadata(&parent)?.dev() {
                return Err(ErrorKind::ResourceBusy.into());
            }
        }
        Ok(Self {
            path: parent.join(&name),
            parent,
            name,
            about,
        })
    }

    /// Whether there is nothing in it. The lock of the copies does not count,
    /// nor what a new file system comes with.
    fn is_empty(&self) -> io::Result<bool> {
        if self.about.is_none() {
            return Ok(true);
        }
        for entry in fs::read_dir(&self.path)? {
            let name = entry?.file_name();
            if name != LOCK && name != "lost+found" {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Its name with something before and after it.
    fn named(&self, before: &str, after: &str) -> PathBuf {
        let mut name = OsString::from(before);
        name.push(&self.name);
        name.push(after);
        self.parent.join(name)
    }
}

/// The folder next to the data folder where the new home is put together.
struct Workshop {
    path: PathBuf,
    rename: Rename,
    /// What an attempt before has left.
    cleared: Option<Cleared>,
    /// Open and locked: one attempt at a time.
    _folder: Held,
}

/// Where the workshop for `target` is.
fn workshop(target: &Target) -> PathBuf {
    target.named(".", ".restoring")
}

impl Workshop {
    /// Make it, after what an attempt before has left was seen to.
    ///
    /// It is next to the data folder, where others may be allowed to write. So
    /// one that is there has to be a folder of the same user, for nobody else.
    fn open(target: &Target, to: To<'_>) -> Result<Self, BackupError> {
        let failed = |error| to.failed(error);
        let path = workshop(target);
        let not_ours = || BackupError::NotOurs {
            folder: path.clone(),
        };
        let was_there = match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => false,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => true,
            Err(error) => return Err(failed(error)),
        };
        let itself = |path: &Path| fs::symlink_metadata(path).map_err(failed);
        if !itself(&path)?.is_dir() {
            return Err(not_ours());
        }
        let folder = open_itself(&path).map_err(|error| match error.kind() {
            ErrorKind::PermissionDenied => not_ours(),
            _ => failed(error),
        })?;
        let about = folder.metadata().map_err(failed)?;
        let is_ours = about.uid() == rustix::process::geteuid().as_raw();
        if !is_ours || !about.is_dir() || about.mode() & 0o077 != 0 {
            return Err(not_ours());
        }
        let folder = Held::new(folder)
            .map_err(failed)?
            .ok_or(BackupError::Busy)?;
        // Another attempt may have ended meanwhile, and taken it away.
        let now = itself(&path)?;
        if (now.dev(), now.ino()) != (about.dev(), about.ino()) {
            return Err(BackupError::Busy);
        }
        let mut workshop = Self {
            path,
            rename,
            cleared: None,
            _folder: folder,
        };
        let kept_aside = workshop.settle(target).map_err(failed)?;
        workshop.cleared = was_there.then_some(Cleared { kept_aside });
        Ok(workshop)
    }

    /// Put an old home in it aside, and remove everything else. Returns where the
    /// old home is now, if there was one.
    fn settle(&self, target: &Target) -> io::Result<Option<PathBuf>> {
        let mut aside = None;
        let (home, note) = (self.path.join(HOME), self.path.join(NOTE));
        let is_there = match fs::symlink_metadata(&home) {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if is_there {
            let is_new = match fs::read(&note) {
                // Not to be read means not to be sure. Then it is kept.
                Ok(ready) => serde_json::from_slice::<Note>(&ready).ok() == Some(Note::of(&home)?),
                // Without a note the folders have not changed places.
                Err(error) if error.kind() == ErrorKind::NotFound => true,
                Err(error) => return Err(error),
            };
            if is_new {
                fs::remove_dir_all(&home)?;
            } else {
                aside = Some(put_aside(self.rename, &home, target)?);
            }
        }
        sync_folder(&self.path)?;
        for name in [NOTE, NOTE_UNFINISHED] {
            match fs::remove_file(self.path.join(name)) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(aside)
    }

    /// Tidy up after the new home is in its place. Returns where the old one is
    /// now, if there was one.
    fn leave(&self, target: &Target, was_empty: bool) -> io::Result<Option<PathBuf>> {
        if was_empty {
            remove(&self.path.join(HOME))?;
        }
        self.settle(target)
    }

    fn close(&self) -> io::Result<()> {
        fs::remove_dir(&self.path)?;
        self.path.parent().map_or(Ok(()), sync_folder)
    }

    /// Put the new home in its place, and the old one here. An error says that
    /// nothing has changed places.
    fn install(&self, target: &Target, is_empty: bool) -> io::Result<()> {
        let home = self.path.join(HOME);
        if target.about.is_none() {
            // Not in the place of one that has come meanwhile.
            rename_new(self.rename, &home, &target.path)?;
        } else {
            let note = serde_json::to_vec(&Note::of(&home)?)?;
            write_note(&self.path, &note)?;
            match (self.rename)(&home, &target.path, RenameFlags::EXCHANGE) {
                // In the place of an empty folder every file system can put one.
                Err(error) if is_empty && is_unknown(error) => {
                    (self.rename)(&home, &target.path, RenameFlags::empty())?;
                }
                exchanged => exchanged?,
            }
        }
        // The names are on the disk a little later if this does not work.
        for folder in [&target.parent, &self.path] {
            if let Err(error) = sync_folder(folder) {
                tracing::warn!(target: "cave_home_backup", "{}: {error}", folder.display());
            }
        }
        Ok(())
    }
}

/// renameat2(2), or in a test a file system that does not know it.
type Rename = fn(&Path, &Path, RenameFlags) -> rustix::io::Result<()>;

fn rename(from: &Path, to: &Path, flags: RenameFlags) -> rustix::io::Result<()> {
    renameat_with(CWD, from, CWD, to, flags)
}

/// What a file system says that does not know the flags of renameat2(2), one of
/// another computer for example.
const fn is_unknown(error: Errno) -> bool {
    matches!(error, Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP)
}

/// Rename a folder to a name that nothing has.
fn rename_new(rename: Rename, from: &Path, to: &Path) -> rustix::io::Result<()> {
    match rename(from, to, RenameFlags::NOREPLACE) {
        // This is an error as well if something else than an empty folder is
        // there by now.
        Err(error) if is_unknown(error) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(Errno::EXIST);
            }
            rename(from, to, RenameFlags::empty())
        }
        renamed => renamed,
    }
}

const NOTE_UNFINISHED: &str = "ready.unfinished";

/// Write the note in full before it has its name.
fn write_note(workshop: &Path, note: &[u8]) -> io::Result<()> {
    let unfinished = workshop.join(NOTE_UNFINISHED);
    let mut file = File::create(&unfinished)?;
    file.write_all(note)?;
    file.sync_all()?;
    fs::rename(unfinished, workshop.join(NOTE))?;
    sync_folder(workshop)
}

/// Move the old home at `home` next to the new one, under a name that says what
/// it is.
fn put_aside(rename: Rename, home: &Path, target: &Target) -> io::Result<PathBuf> {
    let today = Timestamp::now().strftime("%Y-%m-%d").to_string();
    for number in 1.. {
        let number = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let aside = target.named("", &format!(".before-{today}{number}"));
        match rename_new(rename, home, &aside) {
            Ok(()) => {
                // It is there under this name, on the disk now or a little later.
                let _ = sync_folder(&target.parent);
                return Ok(aside);
            }
            Err(Errno::EXIST | Errno::NOTEMPTY) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

fn sync_folder(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// The new home, in which everything is for its owner only until all of it is
/// there.
struct Unpacked<'a> {
    home: &'a Path,
}

impl Unpacked<'_> {
    /// The place for something at `path`, where there is nothing now, in a
    /// folder that exists.
    fn place(&self, path: &Path) -> io::Result<PathBuf> {
        let path = self.home.join(path);
        if let Some(parent) = path.parent() {
            make_folder(parent)?;
        }
        remove(&path)?;
        Ok(path)
    }
}

fn make_folder(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

fn remove(path: &Path) -> io::Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match removed {
        // A folder above it that has become a file has nothing in it any more.
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(())
        }
        removed => removed,
    }
}

impl Sink for Unpacked<'_> {
    fn folder(&mut self, path: &Path) -> io::Result<()> {
        let whole = self.home.join(path);
        if fs::symlink_metadata(&whole).is_ok_and(|about| about.is_file()) {
            fs::remove_file(&whole)?;
        }
        make_folder(&whole)
    }

    fn file(&mut self, path: &Path, changed: u64, content: &mut dyn Read) -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        let mut file = options.open(self.place(path)?)?;
        io::copy(content, &mut file)?;
        if let Some(changed) = UNIX_EPOCH.checked_add(Duration::from_secs(changed)) {
            file.set_times(FileTimes::new().set_modified(changed))?;
        }
        file.sync_all()
    }

    fn remove(&mut self, path: &Path) -> io::Result<()> {
        remove(&self.home.join(path))
    }
}

/// Give everything in the new home its permissions and its owner, and bring the
/// names to the disk.
fn finish(home: &Path, items: &[Item], target: &Target) -> io::Result<()> {
    let is_root = rustix::process::geteuid().is_root();
    // Only root can give something away, and what others make is theirs.
    let owner = target.about.as_ref().filter(|_| is_root);
    let finish_one = |path: &Path, is_folder: bool, mode: u32| -> io::Result<()> {
        // Open before it gets its permissions: a file may be for nobody to read.
        let open = open_itself(&home.join(path))?;
        if open.metadata()?.is_dir() != is_folder {
            return Err(ErrorKind::InvalidData.into());
        }
        if let Some(owner) = owner {
            fchown(&open, Some(owner.uid()), Some(owner.gid()))?;
        }
        // The owner of a folder has to get in, or nobody could remove it again.
        let of_a_folder = if is_folder { 0o700 } else { 0 };
        open.set_permissions(Permissions::from_mode(mode & 0o777 | of_a_folder))?;
        open.sync_all()
    };
    // A part need not say which folders its files are in.
    let mut above: BTreeSet<&Path> = BTreeSet::new();
    for item in items {
        above.extend(item.path.ancestors().skip(1));
    }
    for item in items {
        above.remove(item.path.as_path());
    }
    above.remove(Path::new(""));
    // What is in a folder comes before it: some folders let nobody in.
    for item in items.iter().rev() {
        finish_one(&item.path, item.is_folder(), item.mode)?;
    }
    for path in above.iter().rev() {
        finish_one(path, true, 0o700)?;
    }
    let mode = target.about.as_ref().map_or(0o700, MetadataExt::mode);
    finish_one(Path::new(""), true, mode)
}

#[cfg(test)]
mod tests {
    use super::{RenameFlags, Restore, Target, To, Workshop, rename};
    use crate::copying::Order;
    use crate::{About, RecoveryKey, check};
    use rustix::io::Errno;
    use std::fs;
    use std::path::Path;

    /// A disk of another computer that can only rename.
    fn plain(from: &Path, to: &Path, flags: RenameFlags) -> rustix::io::Result<()> {
        if flags.is_empty() {
            rename(from, to, flags)
        } else {
            Err(Errno::INVAL)
        }
    }

    #[test]
    fn a_disk_that_can_only_rename_takes_a_new_home() -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-plain-{}", std::process::id()));
        fs::create_dir(&folder)?;
        for (name, is_there, content, is_fine) in [
            ("missing", false, None, true),
            ("empty", true, None, true),
            ("home", true, Some("before"), false),
        ] {
            let path = folder.join(name);
            if is_there {
                fs::create_dir(&path)?;
            }
            if let Some(content) = content {
                fs::write(path.join("file"), content)?;
            }
            let to = To {
                data_dir: &path,
                replace: true,
            };
            let target = Target::find(&path)?;
            let mut workshop = Workshop::open(&target, to)?;
            workshop.rename = plain;
            fs::create_dir(workshop.path.join("home"))?;
            fs::write(workshop.path.join("home/file"), "new")?;
            let installed = workshop.install(&target, content.is_none());
            assert_eq!(installed.is_ok(), is_fine, "{name}: {installed:?}");
            let found = fs::read_to_string(path.join("file"))?;
            assert_eq!(found, content.unwrap_or("new"), "{name}");
            workshop.settle(&target)?;
            workshop.close()?;
        }
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    /// While the copy was made, somebody put a file in the place of a folder and
    /// a folder in the place of a file.
    #[test]
    fn a_folder_that_became_a_file_is_one() -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-became-{}", std::process::id()));
        fs::create_dir(&folder)?;
        let key = RecoveryKey::make();
        let about = About {
            program: "1.0.0".to_owned(),
            home: "Our home".to_owned(),
        };
        let order = Order {
            about: &about,
            made: jiff::Timestamp::UNIX_EPOCH,
            locks: &[key.lock()],
            place: &folder,
            scratch: Path::new("/none"),
        };
        let mut copy = Vec::new();
        order.write(&mut copy, |copying| {
            copying.folder(Path::new("a"), 0o700)?;
            copying.file(Path::new("a/b"), 0o600, 3, &mut &b"old"[..])?;
            copying.file(Path::new("c"), 0o600, 3, &mut &b"old"[..])?;
            copying.take_out(Path::new("a/b"));
            copying.file(Path::new("a"), 0o600, 3, &mut &b"new"[..])?;
            copying.folder(Path::new("c"), 0o700)?;
            copying.file(Path::new("c/d"), 0o600, 3, &mut &b"new"[..])
        })?;
        let file = folder.join("copy.age");
        fs::write(&file, copy)?;
        check(&file, &key, "1.0.0")?;
        let restore = Restore {
            file: &file,
            key: &key,
            data_dir: &folder.join("home"),
            replace: false,
            program: "1.0.0",
        };
        restore.run()?;
        assert_eq!(fs::read(folder.join("home/a"))?, b"new");
        assert_eq!(fs::read(folder.join("home/c/d"))?, b"new");
        fs::remove_dir_all(folder)?;
        Ok(())
    }
}
