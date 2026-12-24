// SPDX-License-Identifier: Apache-2.0
//! The file that says who is signed in, so that a restart signs nobody out.
//!
//! [`FILE_NAME`] in the data folder is JSON with a version number. It has the
//! id of each session (`crate::sessions`) and when it was used last, in seconds
//! since 1970:
//!
//! ```json
//! {
//!   "version": 1,
//!   "sessions": {
//!     "5f1c…d02a": 1766476800
//!   }
//! }
//! ```
//!
//! Nothing in it opens the home. It is for its owner only all the same: when
//! somebody was at home last is nobody else's business.
//!
//! It is a list of who need not sign in again. When it is damaged or from a
//! newer version, the hub starts without it and says so in the log, and
//! everybody signs in once more. It is written in full under another name and
//! then takes the place of the one before, so it is not damaged by a power
//! failure. One that has somebody in it who has signed out, and cannot be
//! written, is removed.

use crate::error::PortalError;
use crate::hex;
use crate::limits::SESSIONS;
use crate::sessions::Id;
use crate::settings::Log;
use crate::words;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "portal-sessions.json";

/// The version of the file this program writes, and the only one so far.
const VERSION: u64 = 1;

/// A file with all the sessions there can be has about 6 KiB. Something much
/// larger is not it, and is not read.
const LARGEST_FILE: u64 = 64 * 1024;

/// How far off the times in the file may be, in seconds. It is written at once
/// when a session begins or ends, and once a day for one that is only used.
const DAY: u64 = 24 * 60 * 60;

/// The sessions, each with when it was used last.
pub type Kept = BTreeMap<Id, u64>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u64,
    sessions: BTreeMap<String, u64>,
}

/// The file of one home.
#[derive(Debug)]
pub struct KeptFile {
    folder: PathBuf,
    log: Log,
    /// What is in the file, as far as this program knows.
    says: Option<Kept>,
    /// What the log has been told since the file was written last.
    told: Option<Trouble>,
}

/// Why the file is not up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trouble {
    /// It cannot be written. Everybody in it is signed in all the same.
    Behind,
    /// Somebody in it has signed out, and it cannot be removed either.
    Wrong,
}

impl KeptFile {
    /// The file in `folder`, and the sessions in it: none if it is not there
    /// or cannot be understood.
    ///
    /// # Errors
    /// The file is there and cannot be read.
    pub fn open(folder: PathBuf, log: Log) -> Result<(Self, Kept), PortalError> {
        let path = folder.join(FILE_NAME);
        let says = match read(&path) {
            Ok(content) => {
                let kept = understood(&content);
                if kept.is_none() {
                    log.line(&words::list_is_damaged(&path));
                }
                kept
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Some(Kept::new()),
            Err(reason) => return Err(PortalError::Unreadable { path, reason }),
        };
        let kept = says.clone().unwrap_or_default();
        let file = Self {
            folder,
            log,
            says,
            told: None,
        };
        Ok((file, kept))
    }

    /// Have `kept` in the file, unless it says nearly that already. A session
    /// that is there with a later date keeps that one: it is the clock of the
    /// hub that is behind for a while after a start. When the file cannot be
    /// written the log is told once, and the next change tries again.
    ///
    /// Returns whether nobody is in the file who is not in `kept`. One that
    /// cannot be written and has somebody else in it is removed: everybody signs
    /// in once more after the next start then.
    pub fn save(&mut self, mut kept: Kept) -> bool {
        for (id, date) in &mut kept {
            if let Some(before) = self.says.as_ref().and_then(|says| says.get(id)) {
                *date = (*before).max(*date);
            }
        }
        if self.says.as_ref().is_some_and(|says| is_near(says, &kept)) {
            return true;
        }
        let Err(error) = self.write(&kept) else {
            self.says = Some(kept);
            self.told = None;
            return true;
        };
        let mut before = self.says.iter().flat_map(Kept::keys);
        let trouble = if before.all(|id| kept.contains_key(id)) {
            Trouble::Behind
        } else if self.remove().is_ok() {
            self.says = Some(Kept::new());
            Trouble::Behind
        } else {
            Trouble::Wrong
        };
        if self.told != Some(trouble) {
            let path = self.folder.join(FILE_NAME);
            self.log.line(&match trouble {
                Trouble::Behind => words::list_cannot_be_saved(&path, error),
                Trouble::Wrong => words::list_cannot_be_changed(&path, error),
            });
        }
        self.told = Some(trouble);
        trouble == Trouble::Behind
    }

    fn remove(&self) -> io::Result<()> {
        match fs::remove_file(self.folder.join(FILE_NAME)) {
            // Somebody has done that already.
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            removed => removed?,
        }
        File::open(&self.folder)?.sync_all()
    }

    fn write(&self, kept: &Kept) -> io::Result<()> {
        let stored = Stored {
            version: VERSION,
            sessions: kept
                .iter()
                .map(|(id, used)| (hex::encode(&id.0), *used))
                .collect(),
        };
        let mut content = serde_json::to_vec_pretty(&stored)?;
        content.push(b'\n');
        let unfinished = self.folder.join(format!(".{FILE_NAME}.unfinished"));
        match fs::remove_file(&unfinished) {
            // Left over from a write that was interrupted.
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = cave_home_files::create(&unfinished)?;
        file.write_all(&content)?;
        file.sync_all()?;
        fs::rename(&unfinished, self.folder.join(FILE_NAME))?;
        // The new name is on the disk as well.
        File::open(&self.folder)?.sync_all()
    }
}

/// Whether two lists have the same sessions, at most a day apart.
fn is_near(one: &Kept, other: &Kept) -> bool {
    one.len() == other.len()
        && one
            .iter()
            .zip(other)
            .all(|((id, used), (other, last))| id == other && used.abs_diff(*last) < DAY)
}

/// What the file at `path` holds, or its beginning if it is too large.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut content = Vec::new();
    // Looked at before it is opened: opening something that is no file, a
    // named pipe say, might wait for ever.
    if fs::metadata(path)?.is_file() {
        File::open(path)?
            .take(LARGEST_FILE)
            .read_to_end(&mut content)?;
    }
    Ok(content)
}

/// The sessions in the content of a file, `None` if it is not one this program
/// has written.
fn understood(content: &[u8]) -> Option<Kept> {
    let stored: Stored = serde_json::from_slice(content).ok()?;
    let sessions = stored.sessions.iter();
    let kept: Kept = sessions
        .map(|(id, used)| Some((Id(hex::decode(id.as_bytes())?), *used)))
        .collect::<Option<_>>()?;
    (stored.version == VERSION && kept.len() <= SESSIONS).then_some(kept)
}

#[cfg(test)]
mod tests {
    use super::{DAY, FILE_NAME, Kept, KeptFile};
    use crate::limits::SESSIONS;
    use crate::sessions::Id;
    use crate::testing::{Folder, Lines, TestError, TestResult};
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn open(folder: &Folder) -> Result<(KeptFile, Kept, Lines), TestError> {
        let said = Lines::default();
        let (file, kept) = KeptFile::open(folder.path().to_owned(), said.log())?;
        Ok((file, kept, said))
    }

    fn sessions(count: usize, used: u64) -> Kept {
        let numbers = (0..=u8::MAX).take(count);
        numbers.map(|number| (Id([number; 32]), used)).collect()
    }

    #[test]
    fn what_is_saved_is_there_after_the_next_start() -> TestResult {
        let folder = Folder::new()?;
        let (mut file, kept, _) = open(&folder)?;
        assert_eq!(kept, Kept::new());
        assert!(
            !folder.path().join(FILE_NAME).exists(),
            "there is nothing to save"
        );
        file.save(sessions(SESSIONS, 1_766_476_800));
        let mode = fs::metadata(folder.path().join(FILE_NAME))?
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(mode, 0o600);
        let (_, kept, said) = open(&folder)?;
        assert_eq!(kept, sessions(SESSIONS, 1_766_476_800));
        assert_eq!(said.take(), [""; 0]);
        // Nothing else is left in the folder.
        assert_eq!(fs::read_dir(folder.path())?.count(), 1);
        Ok(())
    }

    /// Every write is a new file, so its number says whether there was one.
    #[test]
    fn a_session_that_is_only_used_is_written_once_a_day() -> TestResult {
        let folder = Folder::new()?;
        let (mut file, ..) = open(&folder)?;
        let number = || fs::metadata(folder.path().join(FILE_NAME)).map(|file| file.ino());
        file.save(sessions(2, 1000));
        let first = number()?;
        file.save(sessions(2, 1000 + DAY - 1));
        assert_eq!(number()?, first);
        file.save(sessions(2, 1000 + DAY));
        let second = number()?;
        assert_ne!(second, first);
        // Whoever comes or goes is written at once.
        file.save(sessions(1, 1000 + DAY));
        assert_eq!(open(&folder)?.1.len(), 1);
        file.save(sessions(3, 1000 + DAY));
        assert_eq!(open(&folder)?.1.len(), 3);
        Ok(())
    }

    /// The clock of a hub without a battery is behind for a while after each
    /// start, and never ahead.
    #[test]
    fn a_date_in_the_file_never_goes_back() -> TestResult {
        let folder = Folder::new()?;
        let (mut file, ..) = open(&folder)?;
        let date = 20_000 * DAY;
        file.save(sessions(2, date));
        // Somebody signs in while it is 1970.
        file.save(sessions(3, 60));
        let kept: Vec<u64> = open(&folder)?.1.into_values().collect();
        assert_eq!(kept, [date, date, 60]);
        // Then the right date is there.
        file.save(sessions(3, date + DAY));
        assert_eq!(open(&folder)?.1, sessions(3, date + DAY));
        Ok(())
    }

    #[test]
    fn a_file_with_more_sessions_than_there_can_be_is_none_of_ours() -> TestResult {
        let folder = Folder::new()?;
        let (mut file, ..) = open(&folder)?;
        file.save(sessions(SESSIONS + 1, 1000));
        let (_, kept, said) = open(&folder)?;
        assert_eq!(kept, Kept::new());
        assert_eq!(said.take().len(), 1);
        Ok(())
    }

    /// The list of before would sign somebody in again who has signed out.
    #[test]
    fn a_file_with_somebody_who_has_signed_out_does_not_stay() -> TestResult {
        let folder = Folder::new()?;
        let (mut file, _, said) = open(&folder)?;
        assert!(file.save(sessions(3, 1000)));
        let in_the_way = folder.path().join(format!(".{FILE_NAME}.unfinished"));
        fs::create_dir(&in_the_way)?;
        // Somebody new is missing in it, and that hurts nobody.
        assert!(file.save(sessions(4, 1000)));
        assert_eq!(open(&folder)?.1, sessions(3, 1000));
        assert!(file.save(sessions(2, 1000)));
        assert_eq!(open(&folder)?.1, Kept::new());
        // The next change tries again, and until then nobody is in it who has
        // signed out.
        assert!(file.save(sessions(1, 1000)));
        let lines = said.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("cannot be saved"), "{lines:?}");
        fs::remove_dir(&in_the_way)?;
        assert!(file.save(sessions(1, 1000)));
        assert_eq!(open(&folder)?.1, sessions(1, 1000));
        Ok(())
    }

    /// Somebody has done what the log says and deleted it. The new list still
    /// cannot be written, and nobody is in the one that is gone.
    #[test]
    fn a_file_that_somebody_has_deleted_has_nobody_in_it() -> TestResult {
        let folder = Folder::new()?;
        let (mut file, _, said) = open(&folder)?;
        assert!(file.save(sessions(2, 1000)));
        fs::create_dir(folder.path().join(format!(".{FILE_NAME}.unfinished")))?;
        fs::remove_file(folder.path().join(FILE_NAME))?;
        assert!(file.save(sessions(1, 1000)));
        let lines = said.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("cannot be saved"), "{lines:?}");
        Ok(())
    }

    #[test]
    fn a_file_that_can_neither_be_written_nor_removed_is_wrong() -> TestResult {
        let folder = Folder::new()?;
        let (mut file, _, said) = open(&folder)?;
        assert!(file.save(sessions(2, 1000)));
        let path = folder.path().join(FILE_NAME);
        fs::remove_file(&path)?;
        fs::create_dir(&path)?;
        assert!(file.save(sessions(3, 1000)));
        // Both are news: that it is behind, and that it is wrong.
        for count in [1, 0] {
            assert!(!file.save(sessions(count, 1000)));
        }
        let lines = said.take();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("cannot be saved"), "{lines:?}");
        assert!(
            lines[1].contains("can neither be saved nor removed"),
            "{lines:?}"
        );
        fs::remove_dir(&path)?;
        assert!(file.save(Kept::new()));
        assert_eq!(open(&folder)?.1, Kept::new());
        Ok(())
    }

    #[test]
    fn a_file_that_cannot_be_written_is_said_once() -> TestResult {
        let folder = Folder::new()?;
        // A folder stands where the file would be.
        fs::create_dir(folder.path().join(FILE_NAME))?;
        let (mut file, kept, said) = open(&folder)?;
        assert_eq!(kept, Kept::new());
        assert_eq!(said.take().len(), 1);
        file.save(sessions(1, 1000));
        file.save(sessions(2, 1000));
        let lines = said.take();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(FILE_NAME), "{lines:?}");
        assert!(lines[0].contains("cannot be saved"), "{lines:?}");
        // It goes on as soon as it can.
        fs::remove_dir(folder.path().join(FILE_NAME))?;
        file.save(sessions(2, 1000));
        assert_eq!(open(&folder)?.1.len(), 2);
        // When it happens again it is said again.
        fs::remove_file(folder.path().join(FILE_NAME))?;
        fs::create_dir(folder.path().join(FILE_NAME))?;
        file.save(sessions(3, 1000));
        assert_eq!(said.take().len(), 1);
        Ok(())
    }
}
