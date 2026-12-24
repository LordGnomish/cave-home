// SPDX-License-Identifier: Apache-2.0
//! The file with the names and rooms of a home.
//!
//! [`FILE_NAME`] in the data folder holds what a home knows about its rooms,
//! devices and entities, and nothing that a device reports. It is JSON with a
//! version number:
//!
//! ```json
//! {
//!   "version": 1,
//!   "rooms": [{ "id": "kitchen", "name": "Kitchen" }],
//!   "devices": [
//!     {
//!       "identifiers": [["tasmota", "00005E005301"]],
//!       "platforms": ["tasmota"],
//!       "name": "Tasmota",
//!       "given_name": "Ceiling",
//!       "room": "kitchen",
//!       "entities": [
//!         {
//!           "entity_id": "light.tasmota",
//!           "platform": "tasmota",
//!           "unique_id": "00005E005301-1",
//!           "name": "Tasmota"
//!         }
//!       ]
//!     }
//!   ],
//!   "entities": []
//! }
//! ```
//!
//! `name` is what the device calls itself, `given_name` what a person calls
//! it; `entities` at the end are those that belong to no device. A device can
//! also have `connections`, `manufacturer`, `model`, `sw_version`,
//! `hw_version`, `serial_number`, and `via`, an identifier of the device it is
//! reached through. What is not known is left out. The ids that the registry
//! gives to devices are not in the file, because it gives new ones at each
//! start.
//!
//! Version 2 can also have `removed`: what adapters have taken out of the home,
//! for when it comes back ([`Removed`]).
//!
//! ```json
//! "removed": {
//!   "devices": [
//!     { "identifiers": [["tasmota", "00005E005301"]], "room": "kitchen" }
//!   ],
//!   "entities": [
//!     {
//!       "entity_id": "light.tasmota",
//!       "platform": "tasmota",
//!       "unique_id": "00005E005301-1",
//!       "given_name": "Ceiling"
//!     }
//!   ]
//! }
//! ```
//!
//! In version 3 a room can also have `other_names`, what a family calls it as
//! well: `"other_names": ["Den", "Lounge"]`.
//!
//! A field this version does not know is damage: to go on without it would
//! lose it with the next write. So a version that adds one has to count the
//! version number up. A file has the lowest number that is enough for what is
//! in it: one without `removed` can be read by a program from before.
//!
//! # Writing
//!
//! The file is written in full under another name, with permissions for its
//! owner only from the first moment, brought to the disk, and only then given
//! its real name in the place of the one before. So it is there in full at
//! every moment, also when the power fails in between.
//!
//! A home reads it when it starts and never again. If somebody else has changed it
//! since, that is put aside before the home writes, and the log says so.

use crate::removed::Removed;
use crate::{DataFolder, HomeError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "names-and-rooms.json";

/// What somebody has written into [`FILE_NAME`] while a home was running.
const BY_HAND: &str = "names-and-rooms.changed-by-hand.json";

/// The latest version of [`FILE_NAME`]. This program reads the ones before it as
/// well.
pub const FILE_VERSION: u64 = 3;

/// What tells a device from all others: an identifier or a connection of a
/// `DeviceInfo`.
pub type Identity = (String, String);

/// What is in the file. The lists are in the order of what the things are
/// known by, so that the same knowledge always gives the same file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stored {
    version: u64,
    pub rooms: Vec<StoredRoom>,
    pub devices: Vec<StoredDevice>,
    /// The entities that belong to no device.
    pub entities: Vec<StoredEntity>,
    /// From version 2 on.
    #[serde(default, skip_serializing_if = "Removed::is_empty")]
    pub removed: Removed,
}

impl Stored {
    pub fn new(
        rooms: Vec<StoredRoom>,
        devices: Vec<StoredDevice>,
        entities: Vec<StoredEntity>,
        removed: Removed,
    ) -> Self {
        let has_other_names = rooms.iter().any(|room| !room.other_names.is_empty());
        let version = match (has_other_names, removed.is_empty()) {
            (true, _) => 3,
            (false, false) => 2,
            (false, true) => 1,
        };
        Self {
            version,
            rooms,
            devices,
            entities,
            removed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredRoom {
    pub id: String,
    pub name: String,
    /// From version 3 on.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub other_names: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredDevice {
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub identifiers: BTreeSet<Identity>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub connections: BTreeSet<Identity>,
    pub platforms: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sw_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hw_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Identity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    pub entities: Vec<StoredEntity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredEntity {
    pub entity_id: String,
    pub platform: String,
    pub unique_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

/// The file of one home, which has the folder for itself.
#[derive(Debug)]
pub struct HomeFile {
    folder: DataFolder,
    path: PathBuf,
    /// What the file says, as far as this program knows.
    says: Stored,
    /// The same as it stands in there. `None` if there was no file.
    content: Option<Vec<u8>>,
    /// Whether it has to be written whatever it says: other users may read it,
    /// or a write has ended in an error and may have changed it all the same.
    is_due: bool,
    /// Whether what somebody else has written into it could be put aside, until
    /// that is said.
    kept: Option<io::Result<()>>,
}

impl HomeFile {
    /// The file in `folder`, and what it says: nothing if it is not there yet.
    ///
    /// # Errors
    /// Nothing can be written in the folder, or the file cannot be used. The
    /// file has not been changed then.
    pub fn open(folder: DataFolder) -> Result<(Self, Stored), HomeError> {
        let path = folder.path().join(FILE_NAME);
        let nothing = Stored::new(Vec::new(), Vec::new(), Vec::new(), Removed::default());
        let (stored, content, is_open) = match read(&path)? {
            Some((stored, content, is_open)) => (stored, Some(content), is_open),
            None => (nothing, None, false),
        };
        let file = Self {
            folder,
            path,
            says: stored.clone(),
            content,
            is_due: is_open,
            kept: None,
        };
        file.try_folder().map_err(|reason| HomeError::Folder {
            folder: file.folder.path().to_owned(),
            reason,
        })?;
        Ok((file, stored))
    }

    /// What was read is `stored` in the words of this program. A person may
    /// have written the same in another order, and that is no reason to write
    /// it anew.
    pub fn says(&mut self, stored: Stored) {
        self.says = stored;
    }

    /// The error that says that the file is damaged.
    pub fn damaged(&self) -> HomeError {
        HomeError::Damaged {
            path: self.path.clone(),
            line: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file has to be written although nothing is new.
    pub const fn is_due(&self) -> bool {
        self.is_due
    }

    /// Have `stored` in the file. Nothing is written when it is there already.
    ///
    /// # Errors
    /// The file could not be written. There is one in full all the same, that
    /// of before in most cases.
    pub fn save(&mut self, stored: Stored) -> io::Result<()> {
        if self.is_due || self.says != stored {
            self.is_due = true;
            self.keep_what_is_new();
            self.write(&stored)?;
            self.say_what_is_kept();
            self.says = stored;
            self.is_due = false;
        }
        Ok(())
    }

    /// See whether files can be created in the folder.
    fn try_folder(&self) -> io::Result<()> {
        let unfinished = unfinished(&self.folder, FILE_NAME);
        create_anew(&unfinished)?;
        fs::remove_file(unfinished)
    }

    /// Put aside what somebody else has written into the file.
    fn keep_what_is_new(&mut self) {
        // Something that is no file, a named pipe say, might be read for ever.
        let is_file = fs::metadata(&self.path).is_ok_and(|found| found.is_file());
        let there = is_file.then(|| fs::read(&self.path)).and_then(Result::ok);
        let Some(new) = there.filter(|there| Some(there) != self.content.as_ref()) else {
            return;
        };
        let kept = write_whole(&self.folder, BY_HAND, &new);
        // After an error it may be there all the same.
        let is_there = fs::read(self.aside()).is_ok_and(|there| there == new);
        self.kept = Some(if is_there { Ok(()) } else { kept });
    }

    /// Where that is.
    fn aside(&self) -> PathBuf {
        self.folder.path().join(BY_HAND)
    }

    /// Have the log say it, now that the file has been written over.
    fn say_what_is_kept(&mut self) {
        let (path, aside) = (self.path.display(), self.aside());
        let aside = aside.display();
        match self.kept.take() {
            None => {}
            Some(Ok(())) => tracing::warn!(
                target: "cave_home_hub",
                "somebody has changed `{path}` while your home was running, and it goes by what \
                 it knew before: that file is `{aside}` now — change names and rooms on the page \
                 of your home, or stop your home first"
            ),
            Some(Err(error)) => tracing::warn!(
                target: "cave_home_hub",
                "somebody has changed `{path}` while your home was running, and it goes by what \
                 it knew before: what was new in that file is lost, because `{aside}` cannot be \
                 written ({error})"
            ),
        }
    }

    fn write(&mut self, stored: &Stored) -> io::Result<()> {
        let mut content = serde_json::to_vec_pretty(stored)?;
        content.push(b'\n');
        let written = write_whole(&self.folder, FILE_NAME, &content);
        // After an error it may be there all the same.
        if written.is_ok() || fs::read(&self.path).is_ok_and(|there| there == content) {
            self.content = Some(content);
        }
        written
    }
}

/// Have `content` in the file `name` in `folder`, which is there in full at
/// every moment.
///
/// # Errors
/// It could not be written. The one of before is there in most cases.
pub fn write_whole(folder: &DataFolder, name: &str, content: &[u8]) -> io::Result<()> {
    let unfinished = unfinished(folder, name);
    let mut file = create_anew(&unfinished)?;
    let written = file
        .write_all(content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&unfinished, folder.path().join(name)));
    if let Err(error) = written {
        let _ = fs::remove_file(unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    folder.sync()
}

/// Where the file `name` in `folder` is while it is written.
fn unfinished(folder: &DataFolder, name: &str) -> PathBuf {
    folder.path().join(format!(".{name}.unfinished"))
}

/// A new, empty file at `path`, for its owner only. What an interrupted write
/// has left there is removed.
fn create_anew(path: &Path) -> io::Result<File> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    cave_home_files::create(path)
}

/// What the file at `path` holds, the same as it stands in there, and whether it
/// has permissions for other users. `None` if there is no such file.
fn read(path: &Path) -> Result<Option<(Stored, Vec<u8>, bool)>, HomeError> {
    let unreadable = |reason| HomeError::Unreadable {
        path: path.to_owned(),
        reason,
    };
    // Looked at before it is opened: opening something that is no file, a
    // named pipe say, might wait for ever.
    let is_open = match fs::metadata(path) {
        Ok(found) if !found.is_file() => {
            return Err(HomeError::Damaged {
                path: path.to_owned(),
                line: None,
            });
        }
        Ok(found) => found.permissions().mode() & 0o077 != 0,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    let content = fs::read(path).map_err(unreadable)?;
    Ok(Some((parse(path, &content)?, content, is_open)))
}

/// What `content` says, which was read from `path`.
fn parse(path: &Path, content: &[u8]) -> Result<Stored, HomeError> {
    /// All that is known about the file of any version.
    #[derive(Deserialize)]
    struct Header {
        version: u64,
    }
    let path = || path.to_owned();
    let damaged = |error: serde_json::Error| HomeError::damaged(path(), content, &error);
    let header: Header = serde_json::from_slice(content).map_err(damaged)?;
    match header.version {
        // There has been none before the first.
        0 => Err(HomeError::Damaged {
            path: path(),
            line: None,
        }),
        1..=FILE_VERSION => serde_json::from_slice(content).map_err(damaged),
        _ => Err(HomeError::Newer { path: path() }),
    }
}

#[cfg(test)]
mod tests {
    use super::{BY_HAND, FILE_NAME, HomeFile, Removed, Stored, StoredRoom};
    use crate::DataFolder;
    use crate::testing::Log;
    use std::collections::BTreeSet;
    use std::error::Error;
    use std::fs;

    fn with_room(name: &str) -> Stored {
        let room = StoredRoom {
            id: "hall".to_owned(),
            name: name.to_owned(),
            other_names: BTreeSet::new(),
        };
        Stored::new(vec![room], Vec::new(), Vec::new(), Removed::default())
    }

    /// The new file has its name, and the disk does not say that it has kept
    /// that. Then nobody knows which of the two is there after a power cut,
    /// and the person takes the new name of the room back.
    #[test]
    fn after_an_error_the_file_is_written_whatever_it_may_say() -> Result<(), Box<dyn Error>> {
        let name = format!("cave-home-hub-storage-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        let (mut file, _) = HomeFile::open(DataFolder::take(path.as_path())?)?;
        file.save(with_room("Hall"))?;

        let whole = std::mem::replace(&mut file.folder, DataFolder::that_keeps_nothing(&path)?);
        assert!(file.save(with_room("Corridor")).is_err());
        assert!(fs::read_to_string(path.join(FILE_NAME))?.contains("Corridor"));
        file.folder = whole;
        file.save(with_room("Hall"))?;
        assert!(fs::read_to_string(path.join(FILE_NAME))?.contains("Hall"));
        fs::remove_dir_all(&path)?;
        Ok(())
    }

    /// Somebody writes into the file while the home runs, and the disk has a bad
    /// moment. The log says what has become of it when it is so, and once.
    #[test]
    fn what_somebody_has_written_is_kept_over_an_error() -> Result<(), Box<dyn Error>> {
        let name = format!("cave-home-hub-storage-kept-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        let (mut file, _) = HomeFile::open(DataFolder::take(path.as_path())?)?;
        file.save(with_room("Hall"))?;
        let log = Log::default();
        let _listening = tracing::subscriber::set_default(log.clone());
        let (names, aside) = (path.join(FILE_NAME), path.join(BY_HAND));

        fs::write(&names, "somebody's")?;
        let whole = std::mem::replace(&mut file.folder, DataFolder::that_keeps_nothing(&path)?);
        assert!(file.save(with_room("Corridor")).is_err());
        assert_eq!(log.said(), [""; 0]);
        file.folder = whole;
        for room in ["Corridor", "Stairs"] {
            file.save(with_room(room))?;
            assert_eq!(fs::read_to_string(&aside)?, "somebody's");
            let said = log.said();
            assert_eq!(said.len(), 1, "{said:?}");
            let says = format!("that file is `{}` now", aside.display());
            assert!(said[0].contains(&says), "{said:?}");
        }

        // Something is in the place where it would be kept. The home does not wait
        // for that.
        fs::remove_file(&aside)?;
        fs::create_dir(&aside)?;
        fs::write(&names, "somebody's")?;
        file.save(with_room("Attic"))?;
        assert!(fs::read_to_string(&names)?.contains("Attic"));
        let said = log.said();
        assert_eq!(said.len(), 2, "{said:?}");
        let says = format!("is lost, because `{}` cannot be written", aside.display());
        assert!(said[1].contains(&says), "{said:?}");

        // Nobody has written anything into this, and to read it would take for ever.
        fs::remove_file(&names)?;
        nix::unistd::mkfifo(&names, nix::sys::stat::Mode::S_IRWXU)?;
        file.save(with_room("Cellar"))?;
        assert!(fs::read_to_string(&names)?.contains("Cellar"));
        assert_eq!(log.said().len(), 2);
        fs::remove_dir_all(&path)?;
        Ok(())
    }
}
