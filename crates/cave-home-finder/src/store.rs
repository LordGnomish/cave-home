// SPDX-License-Identifier: Apache-2.0
//! The file that keeps what was found and what is of no interest, so that a
//! restart asks nobody again.
//!
//! [`FILE_NAME`] in the data folder is JSON with a version number. It is for
//! its owner only: what is in a home is nobody else's business. It is written
//! in full under another name and then takes the place of the one before, so a
//! power failure does not damage it.

use crate::found::Place;
use crate::kind::Kind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "found-devices.json";
/// What a damaged file is called, until the next one.
const DAMAGED: &str = "found-devices.damaged.json";

const VERSION: u64 = 1;

/// A thousand devices need a megabyte. Something much larger is not the file.
const LARGEST: u64 = 16 * 1024 * 1024;

/// A device that was there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptDevice {
    pub id: String,
    pub kind: Kind,
    pub name: Option<String>,
    pub model: Option<String>,
    pub unique_id: String,
    pub place: Place,
    #[serde(default)]
    pub details: BTreeMap<String, String>,
    #[serde(default)]
    pub also: Vec<Kind>,
    pub ids: BTreeSet<String>,
}

/// A device that is of no interest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptIgnored {
    pub id: String,
    pub kind: Kind,
    pub name: Option<String>,
    pub ids: BTreeSet<String>,
}

/// What is in the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kept {
    pub found: Vec<KeptDevice>,
    pub ignored: Vec<KeptIgnored>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u64,
    found: Vec<KeptDevice>,
    ignored: Vec<KeptIgnored>,
}

/// What reading the file has led to.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// This was in it, or there is none yet.
    Kept(Kept),
    /// It could not be understood and is called something else now.
    Damaged,
}

/// The file of one home.
#[derive(Debug, Clone)]
pub struct Store {
    folder: PathBuf,
}

impl Store {
    pub const fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub fn path(&self) -> PathBuf {
        self.folder.join(FILE_NAME)
    }

    /// What is in the file.
    ///
    /// # Errors
    /// The folder cannot be made, or the file is there and cannot be read.
    pub fn read(&self) -> io::Result<Read> {
        fs::create_dir_all(&self.folder)?;
        let mut content = Vec::new();
        match File::open(self.path()) {
            Ok(file) => file.take(LARGEST + 1).read_to_end(&mut content)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(Read::Kept(Kept::default()));
            }
            Err(error) => return Err(error),
        };
        let stored: Option<Stored> = serde_json::from_slice(&content).ok();
        match stored {
            Some(stored) if stored.version == VERSION => Ok(Read::Kept(Kept {
                found: stored.found,
                ignored: stored.ignored,
            })),
            _ => {
                fs::rename(self.path(), self.folder.join(DAMAGED))?;
                Ok(Read::Damaged)
            }
        }
    }

    pub fn write(&self, kept: Kept) -> io::Result<()> {
        let mut content = serde_json::to_vec_pretty(&Stored {
            version: VERSION,
            found: kept.found,
            ignored: kept.ignored,
        })?;
        content.push(b'\n');
        let unfinished = self.folder.join(format!(".{FILE_NAME}.unfinished"));
        remove(&unfinished)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&unfinished)?;
        file.write_all(&content)?;
        file.sync_all()?;
        fs::rename(&unfinished, self.path())?;
        // The new name is on the disk as well.
        File::open(&self.folder)?.sync_all()
    }
}

/// Take away what an interrupted write has left.
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Folder, TestResult};
    use std::os::unix::fs::PermissionsExt as _;

    fn something() -> Kept {
        let ids = BTreeSet::from(["mac:02005eaa0001".to_owned()]);
        let address = "[fe80::9%3]:443".parse().map(|address| vec![address]);
        Kept {
            found: vec![KeptDevice {
                id: "hue_bridge:1".to_owned(),
                kind: Kind::HueBridge,
                name: Some("Hall".to_owned()),
                model: None,
                unique_id: "1".to_owned(),
                place: Place::Network(address.unwrap_or_default()),
                details: BTreeMap::from([("host".to_owned(), "hue.local".to_owned())]),
                also: vec![Kind::Matter],
                ids: ids.clone(),
            }],
            ignored: vec![KeptIgnored {
                id: "printer:2".to_owned(),
                kind: Kind::Printer,
                name: None,
                ids,
            }],
        }
    }

    #[test]
    fn what_is_written_is_read_and_belongs_to_its_owner() -> TestResult {
        let folder = Folder::new()?;
        let store = Store::new(folder.path().join("data"));
        assert_eq!(store.read()?, Read::Kept(Kept::default()));
        store.write(something())?;
        store.write(something())?;
        assert_eq!(store.read()?, Read::Kept(something()));
        let mode = fs::metadata(store.path())?.permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        Ok(())
    }

    #[test]
    fn what_an_interrupted_write_has_left_is_no_hindrance() -> TestResult {
        let folder = Folder::new()?;
        let store = Store::new(folder.path().to_owned());
        fs::write(folder.path().join(".found-devices.json.unfinished"), "{")?;
        store.write(something())?;
        assert_eq!(store.read()?, Read::Kept(something()));
        Ok(())
    }

    #[test]
    fn a_damaged_file_or_a_newer_one_is_put_aside() -> TestResult {
        for content in ["", "{", r#"{"version": 2, "found": [], "ignored": []}"#] {
            let folder = Folder::new()?;
            let store = Store::new(folder.path().to_owned());
            fs::write(store.path(), content)?;
            assert_eq!(store.read()?, Read::Damaged);
            assert_eq!(fs::read_to_string(folder.path().join(DAMAGED))?, content);
            assert_eq!(store.read()?, Read::Kept(Kept::default()));
        }
        Ok(())
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error() -> TestResult {
        let folder = Folder::new()?;
        let store = Store::new(folder.path().to_owned());
        fs::create_dir(store.path())?;
        assert!(store.read().is_err());
        Ok(())
    }
}
