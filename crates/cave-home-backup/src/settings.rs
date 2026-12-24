// SPDX-License-Identifier: Apache-2.0
//! What the home knows about its copies, in two files in the data folder.
//!
//! [`SETTINGS`] says where they go and has the half of the key that locks. It
//! is in every copy, so that a restored home goes on with the same place and
//! key. [`STATUS`] says how the last ones went. It is about this disk, and in
//! no copy.

use crate::contents::{warning, when};
use crate::keep::Keep;
use crate::{BackupError, Kind};
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

pub const SETTINGS: &str = "backup.json";
pub const STATUS: &str = "backup-status.json";

/// The file that is locked while a copy is made. It is always empty.
pub const LOCK: &str = ".backup.lock";

/// The folder for what the parts need while they copy.
pub const SCRATCH: &str = ".backup-scratch";

/// The version of the settings. The first one did not say of which day the key
/// is. It is still read.
const VERSION: u64 = 2;

/// The version of the status. The first one did not say what a copy lacks, the
/// second not which copy lacks nothing, and the third has neither a word for a
/// problem nor since when a home goes without a place. All of them are still
/// read, and one without these two is written as the third.
const STATUS_VERSION: u64 = 4;
const WITHOUT_THESE: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub version: u64,
    /// A number that tells this home from others. It means nothing else.
    pub home: String,
    /// Where the copies go.
    pub folder: PathBuf,
    /// The half of the key that locks.
    pub key: String,
    /// When the key was made up, if that is known.
    #[serde(default)]
    pub key_made: Option<Timestamp>,
    pub keep: Keep,
}

impl Settings {
    pub fn new(home: String, folder: PathBuf, key: String, made: Timestamp) -> Self {
        Self {
            version: VERSION,
            home,
            folder,
            key,
            key_made: Some(made),
            keep: Keep::default(),
        }
    }

    /// Those in `data_dir`, `None` if nobody has chosen a place yet.
    pub fn load(data_dir: &Path) -> Result<Option<Self>, BackupError> {
        load(&data_dir.join(SETTINGS), VERSION)
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), BackupError> {
        let version = VERSION;
        let this = Self {
            version,
            ..self.clone()
        };
        save(data_dir, SETTINGS, &this)
    }
}

/// How the copies of a home are doing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// The last good copy.
    pub last_good: Option<Made>,
    /// The name of the last copy that lacks nothing. It never goes by itself.
    pub last_whole: Option<String>,
    /// Why the last attempt after it has failed.
    pub problem: Option<Problem>,
    /// Since when the home goes without a place for its copies, if it does.
    pub without_place_since: Option<Timestamp>,
}

/// A good copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Made {
    pub made: Timestamp,
    /// The name of its file.
    pub name: String,
    /// The folder it is in.
    pub folder: PathBuf,
    /// How large its file is.
    pub bytes: u64,
    /// What of the home is not in it, because a link leads to something that is
    /// not there.
    #[serde(default)]
    pub left_out: Vec<String>,
    /// How many more there are that are not named.
    #[serde(default)]
    pub left_out_more: usize,
}

impl Made {
    /// When it was made, for a person in the time zone of this computer.
    #[must_use]
    pub fn when(&self) -> String {
        when(self.made)
    }

    /// What the family has to do about it, if something is not in it.
    #[must_use]
    pub fn warning(&self) -> Option<String> {
        warning(&self.left_out, self.left_out_more)
    }
}

/// What is wrong with the copies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Problem {
    /// When it was noticed first.
    pub since: Timestamp,
    /// When it was tried last.
    pub tried: Timestamp,
    /// A sentence for the family.
    pub what: String,
    /// The same in a word.
    #[serde(default)]
    pub kind: Kind,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredStatus {
    version: u64,
    last_good: Option<Made>,
    #[serde(default)]
    last_whole: Option<String>,
    problem: Option<Problem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    without_place_since: Option<Timestamp>,
}

impl Status {
    pub(crate) fn load(data_dir: &Path) -> Result<Self, BackupError> {
        let stored: Option<StoredStatus> = load(&data_dir.join(STATUS), STATUS_VERSION)?;
        Ok(stored.map_or_else(Self::default, |stored| Self {
            last_good: stored.last_good,
            last_whole: stored.last_whole,
            problem: stored.problem,
            without_place_since: stored.without_place_since,
        }))
    }

    pub(crate) fn save(&self, data_dir: &Path) -> Result<(), BackupError> {
        let is_new = self.problem.is_some() || self.without_place_since.is_some();
        let stored = StoredStatus {
            version: if is_new {
                STATUS_VERSION
            } else {
                WITHOUT_THESE
            },
            last_good: self.last_good.clone(),
            last_whole: self.last_whole.clone(),
            problem: self.problem.clone(),
            without_place_since: self.without_place_since,
        };
        save(data_dir, STATUS, &stored)
    }
}

/// What the file at `path` says, `None` if there is none. `newest` is the last
/// version that is known here.
fn load<T: DeserializeOwned>(path: &Path, newest: u64) -> Result<Option<T>, BackupError> {
    let mut content = Vec::new();
    let read = File::open(path).and_then(|file| file.take(1 << 20).read_to_end(&mut content));
    match read {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(reason) => {
            return Err(BackupError::Settings {
                path: path.to_owned(),
                reason,
            });
        }
    }
    let path = path.to_owned();
    // The version first: a newer one may have fields nobody here knows.
    let found: serde_json::Value = serde_json::from_slice(&content).unwrap_or_default();
    match found.get("version").and_then(serde_json::Value::as_u64) {
        Some(version) if (1..=newest).contains(&version) => {}
        Some(version) if version > newest => return Err(BackupError::NewerSettings { path }),
        _ => return Err(BackupError::DamagedSettings { path }),
    }
    let found = serde_json::from_value(found);
    found
        .map(Some)
        .map_err(|_| BackupError::DamagedSettings { path })
}

/// Write the file `name` in full next to its place, for its owner only, and
/// then put it there.
fn save(data_dir: &Path, name: &str, what: &impl Serialize) -> Result<(), BackupError> {
    let path = data_dir.join(name);
    let unfinished = data_dir.join(format!(".{name}.unfinished"));
    let written = write(&unfinished, what)
        .and_then(|()| fs::rename(&unfinished, &path))
        .and_then(|()| File::open(data_dir)?.sync_all());
    written.map_err(|reason| {
        let _ = fs::remove_file(&unfinished);
        BackupError::Settings { path, reason }
    })
}

fn write(path: &Path, what: &impl Serialize) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut text = serde_json::to_vec_pretty(what)?;
    text.push(b'\n');
    let mut file = cave_home_files::create(path)?;
    file.write_all(&text)?;
    file.sync_all()
}
