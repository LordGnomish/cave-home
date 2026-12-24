// SPDX-License-Identifier: Apache-2.0
//! The files that keep what was found and what is of no interest, so that a
//! restart asks nobody again.
//!
//! They are in the data folder: [`FILE_NAME`], which only the finder writes, and
//! [`IGNORED_NAME`], which somebody beside it can change as well (`saved`). Both
//! are JSON with a version number, and for their owner only: what is in a home is
//! nobody else's business. A file is written in full under another name and then
//! takes the place of the one before, so a power failure does not damage it.

use crate::found::{Place, Standing};
use crate::kind::Kind;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "found-devices.json";
/// The name of the one with what is of no interest.
pub const IGNORED_NAME: &str = "ignored-devices.json";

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
    #[serde(default)]
    pub standing: Standing,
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

/// What is in the files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kept {
    pub found: Vec<KeptDevice>,
    pub ignored: Vec<KeptIgnored>,
    /// The ids of the devices that were news once.
    pub told: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Devices {
    version: u64,
    found: Vec<KeptDevice>,
    #[serde(default)]
    told: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Ignored {
    version: u64,
    ignored: Vec<KeptIgnored>,
}

/// A file with a version number.
trait Versioned: DeserializeOwned {
    fn version(&self) -> u64;
}

impl Versioned for Devices {
    fn version(&self) -> u64 {
        self.version
    }
}

impl Versioned for Ignored {
    fn version(&self) -> u64 {
        self.version
    }
}

/// What reading a file has led to.
#[derive(Debug, PartialEq, Eq)]
pub enum Read<T> {
    None,
    Content(T),
    /// It cannot be understood.
    Damaged,
}

/// The files of one home.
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

    pub fn ignored_path(&self) -> PathBuf {
        self.folder.join(IGNORED_NAME)
    }

    /// The devices, and the ids of those that were news. Nothing is changed.
    ///
    /// # Errors
    /// The file is there and cannot be read.
    pub fn found(&self) -> io::Result<Read<(Vec<KeptDevice>, Vec<String>)>> {
        Ok(
            match understood::<Devices>(content(&self.path())?.as_deref()) {
                Read::Content(devices) => Read::Content((devices.found, devices.told)),
                Read::None => Read::None,
                Read::Damaged => Read::Damaged,
            },
        )
    }

    /// What is of no interest. Nothing is changed.
    ///
    /// # Errors
    /// The file is there and cannot be read.
    pub fn ignored(&self) -> io::Result<Read<Vec<KeptIgnored>>> {
        Ok(
            match understood::<Ignored>(self.ignored_content()?.as_deref()) {
                Read::Content(ignored) => Read::Content(ignored.ignored),
                Read::None => Read::None,
                Read::Damaged => Read::Damaged,
            },
        )
    }

    /// The file with what is of no interest, to see whether it has changed.
    pub fn ignored_content(&self) -> io::Result<Option<Vec<u8>>> {
        content(&self.ignored_path())
    }

    /// What is in both files, for the start. A damaged one is called something
    /// else afterwards, and its path is in the second list.
    ///
    /// # Errors
    /// The folder cannot be made, or a file is there and cannot be read.
    pub fn begin(&self) -> Result<(Kept, Vec<PathBuf>), (PathBuf, io::Error)> {
        let (path, ignored_path) = (self.path(), self.ignored_path());
        let of = |path: &Path| {
            let path = path.to_owned();
            move |error| (path, error)
        };
        cave_home_files::create_folder(&self.folder).map_err(of(&path))?;
        let mut kept = Kept::default();
        let mut damaged = Vec::new();
        match self.found().map_err(of(&path))? {
            Read::Content((found, told)) => (kept.found, kept.told) = (found, told),
            Read::None => {}
            Read::Damaged => damaged.push(path),
        }
        match self.ignored().map_err(of(&ignored_path))? {
            Read::Content(ignored) => kept.ignored = ignored,
            Read::None => {}
            Read::Damaged => damaged.push(ignored_path),
        }
        for path in &damaged {
            fs::rename(path, path.with_extension("damaged.json")).map_err(of(path))?;
        }
        Ok((kept, damaged))
    }

    pub fn write_found(&self, found: Vec<KeptDevice>, told: Vec<String>) -> io::Result<()> {
        let version = VERSION;
        let devices = Devices {
            version,
            found,
            told,
        };
        self.write(FILE_NAME, &devices)
    }

    pub fn write_ignored(&self, ignored: Vec<KeptIgnored>) -> io::Result<()> {
        let version = VERSION;
        self.write(IGNORED_NAME, &Ignored { version, ignored })
    }

    fn write(&self, name: &str, stored: &impl Serialize) -> io::Result<()> {
        let mut content = serde_json::to_vec_pretty(stored)?;
        content.push(b'\n');
        let unfinished = self.folder.join(format!(".{name}.unfinished"));
        remove(&unfinished)?;
        let mut file = cave_home_files::create(&unfinished)?;
        file.write_all(&content)?;
        file.sync_all()?;
        fs::rename(&unfinished, self.folder.join(name))?;
        // The new name is on the disk as well.
        File::open(&self.folder)?.sync_all()
    }
}

fn content(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut content = Vec::new();
    match File::open(path) {
        Ok(file) => file.take(LARGEST + 1).read_to_end(&mut content)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some(content))
}

fn understood<T: Versioned>(content: Option<&[u8]>) -> Read<T> {
    let Some(content) = content else {
        return Read::None;
    };
    match serde_json::from_slice::<T>(content) {
        Ok(stored) if stored.version() == VERSION => Read::Content(stored),
        _ => Read::Damaged,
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
                standing: Standing::AtHome,
                ids: ids.clone(),
            }],
            ignored: vec![KeptIgnored {
                id: "printer:2".to_owned(),
                kind: Kind::Printer,
                name: None,
                ids,
            }],
            told: vec!["mac:02005eaa0001".to_owned()],
        }
    }

    fn write(store: &Store, kept: Kept) -> io::Result<()> {
        store.write_found(kept.found, kept.told)?;
        store.write_ignored(kept.ignored)
    }

    fn begin(store: &Store) -> io::Result<(Kept, Vec<PathBuf>)> {
        store.begin().map_err(|(_, error)| error)
    }

    #[test]
    fn what_is_written_is_read_and_belongs_to_its_owner() -> TestResult {
        let folder = Folder::new()?;
        let store = Store::new(folder.path().join("data"));
        assert_eq!(begin(&store)?, (Kept::default(), Vec::new()));
        write(&store, something())?;
        write(&store, something())?;
        assert_eq!(begin(&store)?, (something(), Vec::new()));
        for path in [store.path(), store.ignored_path()] {
            let mode = fs::metadata(path)?.permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        Ok(())
    }

    #[test]
    fn what_an_interrupted_write_has_left_is_no_hindrance() -> TestResult {
        let folder = Folder::new()?;
        let store = Store::new(folder.path().to_owned());
        fs::write(folder.path().join(".found-devices.json.unfinished"), "{")?;
        write(&store, something())?;
        assert_eq!(begin(&store)?.0, something());
        Ok(())
    }

    #[test]
    fn a_damaged_file_or_a_newer_one_is_put_aside_and_the_other_one_counts() -> TestResult {
        for content in ["", "{", r#"{"version": 2, "found": [], "ignored": []}"#] {
            let folder = Folder::new()?;
            let store = Store::new(folder.path().to_owned());
            write(&store, something())?;
            fs::write(store.path(), content)?;
            assert_eq!(store.found()?, Read::Damaged);
            let (kept, damaged) = begin(&store)?;
            assert_eq!(damaged, [store.path()]);
            assert_eq!(kept.found, []);
            assert_eq!(kept.ignored, something().ignored);
            let aside = folder.path().join("found-devices.damaged.json");
            assert_eq!(fs::read_to_string(aside)?, content);
            assert_eq!(begin(&store)?.1, [""; 0].map(PathBuf::from));
        }
        Ok(())
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error() -> TestResult {
        let folder = Folder::new()?;
        let store = Store::new(folder.path().to_owned());
        fs::create_dir(store.ignored_path())?;
        assert!(begin(&store).is_err());
        Ok(())
    }
}
