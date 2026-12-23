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
//! A field this version does not know is damage: to go on without it would
//! lose it with the next write. So a version that adds one has to count the
//! version number up.
//!
//! # Writing
//!
//! The file is written in full under another name, with permissions for its
//! owner only from the first moment, brought to the disk, and only then given
//! its real name in the place of the one before. So it is there in full at
//! every moment, also when the power fails in between.

use crate::HomeError;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "names-and-rooms.json";

/// The version of the file this program writes, and the only one so far.
const VERSION: u64 = 1;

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
}

impl Stored {
    pub const fn new(
        rooms: Vec<StoredRoom>,
        devices: Vec<StoredDevice>,
        entities: Vec<StoredEntity>,
    ) -> Self {
        Self {
            version: VERSION,
            rooms,
            devices,
            entities,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredRoom {
    pub id: String,
    pub name: String,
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

/// The file of one home.
#[derive(Debug)]
pub struct HomeFile {
    folder: PathBuf,
    path: PathBuf,
    /// What the file says, as far as this program knows.
    says: Stored,
    /// Whether it has to be written whatever it says: other users may read it.
    is_due: bool,
}

impl HomeFile {
    /// The file in `folder`, and what it says: nothing if it is not there yet.
    /// The folder is created if it is missing, for its owner only.
    ///
    /// # Errors
    /// Nothing can be written in the folder, or the file cannot be used. The
    /// file has not been changed then.
    pub fn open(folder: PathBuf) -> Result<(Self, Stored), HomeError> {
        let path = folder.join(FILE_NAME);
        let nothing = Stored::new(Vec::new(), Vec::new(), Vec::new());
        let (stored, is_open) = read(&path)?.unwrap_or((nothing, false));
        let file = Self {
            folder,
            path,
            says: stored.clone(),
            is_due: is_open,
        };
        file.try_folder().map_err(|reason| HomeError::Folder {
            folder: file.folder.clone(),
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
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file has to be written although nothing has changed.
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
            self.write(&stored)?;
            self.says = stored;
            self.is_due = false;
        }
        Ok(())
    }

    /// Create the folder if it is missing, and see whether files can be
    /// created in it.
    fn try_folder(&self) -> io::Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)?;
        self.create_unfinished()?;
        fs::remove_file(self.unfinished())
    }

    /// The name the file has while it is written.
    fn unfinished(&self) -> PathBuf {
        self.folder.join(format!(".{FILE_NAME}.unfinished"))
    }

    /// A new, empty file under that name, for its owner only. What an
    /// interrupted write has left there is removed.
    fn create_unfinished(&self) -> io::Result<File> {
        let path = self.unfinished();
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }

    fn write(&self, stored: &Stored) -> io::Result<()> {
        let mut content = serde_json::to_vec_pretty(stored)?;
        content.push(b'\n');
        let mut file = self.create_unfinished()?;
        let written = file
            .write_all(&content)
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(self.unfinished(), &self.path));
        if let Err(error) = written {
            let _ = fs::remove_file(self.unfinished());
            return Err(error);
        }
        // The new name is on the disk as well.
        File::open(&self.folder)?.sync_all()
    }
}

/// What the file at `path` holds, and whether it has permissions for other
/// users. `None` if there is no such file.
fn read(path: &Path) -> Result<Option<(Stored, bool)>, HomeError> {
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
            });
        }
        Ok(found) => found.permissions().mode() & 0o077 != 0,
        // Without its folder there is no file either. The folder is seen to
        // afterwards.
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(unreadable(error)),
    };
    let content = fs::read(path).map_err(unreadable)?;
    Ok(Some((parse(path, &content)?, is_open)))
}

/// What `content` says, which was read from `path`.
fn parse(path: &Path, content: &[u8]) -> Result<Stored, HomeError> {
    /// All that is known about the file of any version.
    #[derive(Deserialize)]
    struct Header {
        version: u64,
    }
    let path = || path.to_owned();
    let damaged = |_| HomeError::Damaged { path: path() };
    let header: Header = serde_json::from_slice(content).map_err(damaged)?;
    match header.version.cmp(&VERSION) {
        Ordering::Greater => Err(HomeError::Newer { path: path() }),
        Ordering::Equal => serde_json::from_slice(content).map_err(damaged),
        // There has been none before the first.
        Ordering::Less => Err(HomeError::Damaged { path: path() }),
    }
}
