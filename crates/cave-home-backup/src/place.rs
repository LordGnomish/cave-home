// SPDX-License-Identifier: Apache-2.0
//! The folder for the copies: on a USB stick, or on the drive of another
//! computer.
//!
//! The folder where a stick appears is there without the stick as well, and
//! is then on the disk that the copies are to outlive. So the folder has a
//! file ([`REMARK`]) that says which home it belongs to, from the moment it is
//! chosen. A folder without it is not the place. All files are reached by the
//! open folder and not by its path: what is mounted or taken away meanwhile
//! does not lead them somewhere else.

use crate::BackupError;
use crate::copying::hex;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use rustix::fs::{
    AtFlags, Dir, Gid, Mode, OFlags, RenameFlags, Uid, fchown, openat, renameat, renameat_with,
    statat, unlinkat,
};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The file that says whose copies these are.
pub const REMARK: &str = "about-these-copies.txt";

/// The line in it that counts, before the number of the home.
const WHOSE: &str = "home: ";

/// What the names of copies that are not finished begin and end with. Between
/// them is what tells the hubs from each other that write here: a home that was
/// restored onto a second computer has the same number as the first.
const UNFINISHED: &str = "unfinished-copy";
const UNFINISHED_END: &str = ".part";

/// After what time the unfinished copy of another hub is certainly left over.
const LEFT_OVER: i64 = 24 * 3_600;

/// What the names of copies begin and end with.
const BEGIN: &str = "cave-home-";
const END: &str = ".age";

/// The time in the name of a copy, in UTC. FAT has no colons in names.
const TIME: &str = "%Y-%m-%d-%H%M%SZ";

/// Where a system puts sticks and the drives of other computers.
///
/// They are in the Filesystem Hierarchy Standard 3.0, sections 3.11 and 3.12, and in
/// udisks(8). The unit of the package lets the home write below these and no others.
pub const FOR_DISKS: [&str; 3] = ["/media", "/mnt", "/run/media"];

/// The folder, open.
pub struct Place {
    path: PathBuf,
    folder: File,
    /// The name of the copy that this hub has not finished.
    unfinished: String,
    /// Whoever owns the home owns its copies.
    owner: Option<(Uid, Gid)>,
}

/// Which home the remark in a folder names.
enum Whose {
    Nobody,
    Home(String),
}

impl Place {
    /// The folder at `path`, which belongs to the home with the number `home`.
    pub fn open(path: &Path, home: &str, data_dir: &Path) -> Result<Self, BackupError> {
        let place = Self::folder(path, data_dir)?;
        match place.whose()? {
            Whose::Home(found) if found == home => Ok(place),
            Whose::Home(_) => Err(BackupError::OtherHome {
                folder: path.to_owned(),
            }),
            Whose::Nobody => Err(BackupError::NotThere {
                folder: path.to_owned(),
            }),
        }
    }

    /// The folder at `path`, if it can belong to the home with the number
    /// `home`. Nothing is written yet.
    pub fn choose(path: &Path, home: &str, data_dir: &Path) -> Result<Self, BackupError> {
        let place = Self::folder(path, data_dir)?;
        match place.whose()? {
            Whose::Home(found) if found == home => {}
            // One without copies loses none. It may be what is left of this
            // home, if the power failed while the place was chosen.
            Whose::Home(_) if !place.copies()?.is_empty() => {
                return Err(BackupError::OtherHome {
                    folder: path.to_owned(),
                });
            }
            _ => {}
        }
        Ok(place)
    }

    /// Have it belong to the home with the number `home` from now on.
    pub fn mark(&self, home: &str) -> Result<(), BackupError> {
        match self.whose()? {
            Whose::Home(found) if found == home => Ok(()),
            _ => self.write_remark(home).map_err(|error| self.failed(error)),
        }
    }

    fn folder(path: &Path, data_dir: &Path) -> Result<Self, BackupError> {
        let failed = |reason: io::Error| match reason.kind() {
            io::ErrorKind::NotFound => BackupError::NotThere {
                folder: path.to_owned(),
            },
            _ => BackupError::writing(path, reason),
        };
        let folder = File::open(path).map_err(failed)?;
        if !folder.metadata().map_err(failed)?.is_dir() {
            return Err(failed(io::ErrorKind::NotADirectory.into()));
        }
        let owner = std::fs::metadata(data_dir).ok();
        let owner = owner.filter(|_| rustix::process::geteuid().is_root());
        Ok(Self {
            path: path.to_owned(),
            folder,
            unfinished: format!("{UNFINISHED}-{}{UNFINISHED_END}", this_hub(data_dir)),
            owner: owner.map(|home| (Uid::from_raw(home.uid()), Gid::from_raw(home.gid()))),
        })
    }

    /// Give the folder to whoever the home belongs to, if this is root and nobody
    /// else has it.
    ///
    /// The home makes the copies of every night as a user of its own, and a disk
    /// that was formatted belongs to root. A disk without owners, as with FAT,
    /// stays as it is, and [`Backup::can_write`](crate::Backup::can_write) says
    /// what comes of it.
    pub fn give(&self) -> io::Result<()> {
        let Some((user, group)) = self.owner else {
            return Ok(());
        };
        let about = self.folder.metadata()?;
        // Not the path it was opened by: a link in that may lead anywhere.
        let place = std::fs::read_link(format!("/proc/self/fd/{}", self.folder.as_raw_fd()))?;
        let around = std::fs::metadata(place.join(".."))?;
        if is_for_a_home(&place, about.uid(), about.dev() != around.dev()) {
            fchown(&self.folder, Some(user), Some(group))?;
        }
        Ok(())
    }

    /// Its device and its number, which tell it from all other folders.
    pub fn identity(&self) -> Result<(u64, u64), BackupError> {
        let about = self.folder.metadata().map_err(|error| self.failed(error))?;
        Ok((about.dev(), about.ino()))
    }

    /// Whether it is on the same disk as `folder`.
    pub fn is_on_the_disk_of(&self, folder: &Path) -> io::Result<bool> {
        Ok(self.folder.metadata()?.dev() == std::fs::metadata(folder)?.dev())
    }

    fn failed(&self, reason: io::Error) -> BackupError {
        BackupError::writing(&self.path, reason)
    }

    fn whose(&self) -> Result<Whose, BackupError> {
        let file = match self.reading(REMARK) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Whose::Nobody),
            Err(error) => return Err(self.failed(error)),
        };
        let mut remark = Vec::new();
        let read = file.take(4096).read_to_end(&mut remark);
        read.map_err(|error| self.failed(error))?;
        let remark = String::from_utf8_lossy(&remark);
        let home = remark.lines().find_map(|line| line.strip_prefix(WHOSE));
        // An empty remark is what a stick may have that was pulled out while it
        // was chosen.
        Ok(home.map_or(Whose::Nobody, |home| Whose::Home(home.trim().to_owned())))
    }

    fn write_remark(&self, home: &str) -> io::Result<()> {
        let remark = format!(
            "These are the copies of a home with cave-home. They are locked: only the key on the \
             paper opens them.\n\nYour home puts a new copy here and removes old ones by itself. \
             Leave this file where it is: without it your home does not know this place any \
             more.\n\n{WHOSE}{home}\n"
        );
        let mut file = self.create(&self.unfinished)?;
        let written = file
            .write_all(remark.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| {
                Ok(renameat(
                    &self.folder,
                    self.unfinished.as_str(),
                    &self.folder,
                    REMARK,
                )?)
            });
        if written.is_err() {
            let _ = self.remove_file(&self.unfinished);
        }
        written.and_then(|()| self.sync())
    }

    fn reading(&self, name: &str) -> io::Result<File> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        Ok(openat(&self.folder, name, flags, Mode::empty())?.into())
    }

    /// An empty file in the place of whatever has that name.
    fn create(&self, name: &str) -> io::Result<File> {
        self.remove_file(name)?;
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let mode = Mode::RUSR | Mode::WUSR;
        let file = openat(&self.folder, name, flags, mode)?;
        if let Some((user, group)) = self.owner {
            // A stick with FAT knows no owners.
            let _ = fchown(&file, Some(user), Some(group));
        }
        Ok(file.into())
    }

    fn remove_file(&self, name: &str) -> io::Result<()> {
        match unlinkat(&self.folder, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Bring the names to the disk. Some file systems cannot, and need not be
    /// asked.
    fn sync(&self) -> io::Result<()> {
        match self.folder.sync_all() {
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
            result => result,
        }
    }

    /// The copies that are here, by the time they were made.
    pub fn copies(&self) -> Result<BTreeMap<Timestamp, String>, BackupError> {
        let failed = |error: Errno| self.failed(error.into());
        let mut copies = BTreeMap::new();
        for entry in Dir::read_from(&self.folder).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if let Some(time) = time_in(name) {
                copies.insert(time, name.to_owned());
            }
        }
        Ok(copies)
    }

    pub fn remove(&self, name: &str) -> Result<(), BackupError> {
        self.remove_file(name).map_err(|error| self.failed(error))
    }

    /// Begin a new copy.
    pub fn begin(&self) -> Result<Unfinished<'_>, BackupError> {
        let file = self.create(&self.unfinished);
        let file = file.map_err(|error| self.failed(error))?;
        // What others have left takes room, and is no reason not to go on.
        if let Err(error) = self.remove_left_over(&file) {
            tracing::warn!(target: "cave_home_backup", "{}: {error}", self.path.display());
        }
        Ok(Unfinished {
            file,
            place: self,
            is_finished: false,
        })
    }

    /// Remove the unfinished copies of other hubs that are a day older than
    /// `new`, which was made just now: both times are of the clock of this disk.
    fn remove_left_over(&self, new: &File) -> io::Result<()> {
        let now = new.metadata()?.mtime();
        for entry in Dir::read_from(&self.folder)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            let is_unfinished = name.starts_with(UNFINISHED) && name.ends_with(UNFINISHED_END);
            if !is_unfinished || name == self.unfinished {
                continue;
            }
            // Its hub may have finished it just now.
            let Ok(about) = self.reading(name).and_then(|file| file.metadata()) else {
                continue;
            };
            if about.is_file() && now.saturating_sub(about.mtime()) > LEFT_OVER {
                self.remove_file(name)?;
            }
        }
        Ok(())
    }
}

/// Whether root gives the folder at `place` to a home that has its copies there:
/// it belongs to root, and it is on a disk that somebody has connected.
/// `is_a_disk` says whether another disk begins there.
fn is_for_a_home(place: &Path, owner: u32, is_a_disk: bool) -> bool {
    let is_there = |around: &&str| {
        let around = Path::new(around);
        place.starts_with(around) && (place != around || is_a_disk)
    };
    Uid::from_raw(owner).is_root() && FOR_DISKS.iter().any(is_there)
}

/// What tells this hub, with its home in `data_dir`, from others: always the
/// same here, and another one on another computer (machine-id(5)).
fn this_hub(data_dir: &Path) -> String {
    let mut sum = Sha256::new();
    sum.update(std::fs::read("/etc/machine-id").unwrap_or_default());
    let data_dir = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_owned());
    sum.update(data_dir.as_os_str().as_bytes());
    let mut hub = hex(&sum.finalize().into());
    hub.truncate(8);
    hub
}

/// A copy that does not have its name yet. It goes when this is dropped before
/// it is [finished](Self::finish).
pub struct Unfinished<'a> {
    pub file: File,
    place: &'a Place,
    is_finished: bool,
}

impl Unfinished<'_> {
    /// Bring it to the disk, and open it to read what the disk has of it, and
    /// not what the memory has.
    pub fn read_again(&self) -> io::Result<File> {
        self.file.sync_all()?;
        let file = self.place.reading(&self.place.unfinished)?;
        #[cfg(target_os = "linux")]
        rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed)?;
        Ok(file)
    }

    /// Give the copy that was made at `made` its name, from which on it is a
    /// good one. If another hub has a copy of the same second here, the name says
    /// one of the next.
    pub fn finish(mut self, made: Timestamp) -> io::Result<String> {
        let (folder, from) = (&self.place.folder, self.place.unfinished.as_str());
        for later in 0..60 {
            let name = name_of(made + SignedDuration::from_secs(later));
            let mut renamed = renameat_with(folder, from, folder, &name, RenameFlags::NOREPLACE);
            // Not every file system of another computer knows that.
            if matches!(renamed, Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP)) {
                renamed = match statat(folder, &name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(_) => Err(Errno::EXIST),
                    Err(Errno::NOENT) => renameat(folder, from, folder, &name),
                    Err(error) => Err(error),
                };
            }
            match renamed {
                Ok(()) => {
                    self.is_finished = true;
                    self.place.sync()?;
                    return Ok(name);
                }
                Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if !self.is_finished {
            let _ = self.place.remove_file(&self.place.unfinished);
        }
    }
}

/// The name of a copy that was made at `time`.
fn name_of(time: Timestamp) -> String {
    format!("{BEGIN}{}{END}", time.strftime(TIME))
}

/// When the copy with this name was made. `None` for a name that is not of a
/// copy, or not in every sign: a person may have given it to one that is to
/// stay.
fn time_in(name: &str) -> Option<Timestamp> {
    let time = name.strip_prefix(BEGIN)?.strip_suffix(END)?;
    let time = DateTime::strptime(TIME, time).ok()?;
    let time = TimeZone::UTC.to_timestamp(time).ok()?;
    (name_of(time) == name).then_some(time)
}

#[cfg(test)]
mod tests {
    use super::{is_for_a_home, name_of, time_in};
    use jiff::Timestamp;
    use std::path::Path;

    /// The folder of a disk that belongs to nobody in particular, and no other one:
    /// the rest of the computer is not for the home, and what belongs to somebody
    /// stays theirs.
    #[test]
    fn root_gives_the_home_a_folder_on_a_disk_and_nothing_else() {
        for (place, owner, is_a_disk, is_given) in [
            ("/media/stick", 0, true, true),
            ("/media/stick/copies", 0, false, true),
            ("/mnt/drive", 0, true, true),
            ("/run/media/anna/STICK", 0, true, true),
            // Somebody has mounted a stick right there, or nobody has.
            ("/mnt", 0, true, true),
            ("/mnt", 0, false, false),
            ("/media", 0, false, false),
            ("/media/anna/STICK", 1000, true, false),
            ("/", 0, true, false),
            ("/boot", 0, true, false),
            ("/home", 0, true, false),
            ("/srv/copies", 0, false, false),
            ("/mediathek/stick", 0, true, false),
        ] {
            let found = is_for_a_home(Path::new(place), owner, is_a_disk);
            assert_eq!(found, is_given, "{place} of {owner}");
        }
    }

    #[test]
    fn only_the_names_given_here_are_those_of_copies() -> Result<(), jiff::Error> {
        let time: Timestamp = "2027-01-02T03:04:05Z".parse()?;
        assert_eq!(name_of(time), "cave-home-2027-01-02-030405Z.age");
        assert_eq!(time_in(&name_of(time)), Some(time));
        for other in [
            "cave-home-2027-01-02-030405Z (1).age",
            "cave-home-2027-1-2-030405Z.age",
            "cave-home-2027-13-02-030405Z.age",
            "cave-home-before-the-holidays.age",
            "2027-01-02-030405Z.age",
            "cave-home-2027-01-02-030405Z.age.old",
        ] {
            assert_eq!(time_in(other), None, "{other}");
        }
        Ok(())
    }
}
