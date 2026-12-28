// SPDX-License-Identifier: Apache-2.0
//! What the helpers are worth, in a file in the data folder of the home.
//!
//! Home Assistant writes this every quarter of an hour and when it stops
//! (`helpers/restore_state.py`, release 2026.5.2). A power failure must not
//! take back what somebody has set, so here it is written a second after a
//! change, and every minute while changes go on ([`crate::saving`]). As there, something that is not in the configuration any more is
//! remembered for a week.

use crate::HelpersError;
use crate::kinds::Saved;
use crate::value;
use crate::when::iso;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use time::{Duration, OffsetDateTime};

/// The file in the data folder of the home.
pub const FILE_NAME: &str = "helpers.json";

const VERSION: u64 = 1;

/// How long something is remembered that nobody has written down any more.
const WEEK: Duration = Duration::days(7);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Remembered {
    /// `None` for something that was in no file when this began to remember it.
    #[serde(flatten)]
    worth: Option<Saved>,
    /// Since when it is not in the configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gone_since: Option<String>,
}

impl Remembered {
    fn is_forgotten(&self, now: OffsetDateTime) -> bool {
        let since = self.gone_since.as_deref().and_then(value::date_time);
        let since = since.and_then(|(since, offset)| Some(since.assume_offset(offset?)));
        since.is_some_and(|since| now - since >= WEEK)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    version: u64,
    states: BTreeMap<String, Remembered>,
}

#[derive(Debug)]
pub struct Memory {
    path: PathBuf,
    states: Mutex<BTreeMap<String, Remembered>>,
    /// Whether something is not in the file yet.
    is_due: AtomicBool,
    /// Held while the file is written. Nobody who changes something in the
    /// home waits for this: a disk can take its time.
    writing: Mutex<()>,
}

impl Memory {
    /// What the file in `folder` says. One that is damaged is put aside: the
    /// home does not wait for it, and every helper begins as if it was new.
    pub fn open(folder: &Path) -> Result<Self, HelpersError> {
        let path = folder.join(FILE_NAME);
        let states = match fs::read(&path) {
            Ok(content) => match read(&content) {
                Read::States(states) => states,
                Read::Newer => return Err(HelpersError::Newer { path }),
                Read::Damaged => {
                    put_aside(&path);
                    BTreeMap::new()
                }
            },
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(reason) => return Err(HelpersError::Unreadable { path, reason }),
        };
        Ok(Self {
            path,
            states: Mutex::new(states),
            is_due: AtomicBool::new(false),
            writing: Mutex::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What `id` was worth, if that is remembered `now`.
    pub fn get(&self, id: &str, now: OffsetDateTime) -> Option<Saved> {
        let thing = self.states.lock().get(id).cloned();
        thing.filter(|thing| !thing.is_forgotten(now))?.worth
    }

    /// Whether the week of `id`, which is not in the configuration, is over
    /// `now`. For one that nobody remembers it begins.
    pub fn is_forgotten(&self, id: &str, now: OffsetDateTime) -> bool {
        let mut states = self.states.lock();
        if let Some(thing) = states.get(id) {
            return thing.is_forgotten(now);
        }
        let begins = Remembered {
            worth: None,
            gone_since: Some(iso(now)),
        };
        states.insert(id.to_owned(), begins);
        drop(states);
        self.is_due();
        false
    }

    /// `id` is worth this now. Returns whether that is something else than
    /// before.
    pub fn set(&self, id: &str, worth: Saved) -> bool {
        let thing = Remembered {
            worth: Some(worth),
            gone_since: None,
        };
        let mut states = self.states.lock();
        let is_new = states.get(id) != Some(&thing);
        if is_new {
            states.insert(id.to_owned(), thing);
        }
        is_new
    }

    /// Only what is among `ids` is in the configuration since `now`, and what
    /// was taken out more than a week ago is forgotten. Returns whether
    /// something has changed.
    pub fn only(&self, ids: impl Fn(&str) -> bool, now: OffsetDateTime) -> bool {
        let mut states = self.states.lock();
        let before = states.len();
        states.retain(|_, thing| !thing.is_forgotten(now));
        let mut is_new = states.len() < before;
        for (id, thing) in states.iter_mut() {
            if !ids(id) && thing.gone_since.is_none() {
                thing.gone_since = Some(iso(now));
                is_new = true;
            }
        }
        drop(states);
        is_new
    }

    /// Something is not in the file yet.
    pub fn is_due(&self) {
        self.is_due.store(true, Ordering::SeqCst);
    }

    /// Whether something is not in the file yet.
    pub fn has_more(&self) -> bool {
        self.is_due.load(Ordering::SeqCst)
    }

    /// Write what is not in the file yet.
    pub fn save(&self) -> io::Result<()> {
        let writing = self.writing.lock();
        if !self.is_due.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        let stored = Stored {
            version: VERSION,
            states: self.states.lock().clone(),
        };
        let written = write(&self.path, &stored);
        if written.is_err() {
            self.is_due();
        }
        drop(writing);
        written
    }
}

enum Read {
    States(BTreeMap<String, Remembered>),
    Newer,
    Damaged,
}

fn read(content: &[u8]) -> Read {
    /// All that is known about the file of any version.
    #[derive(Deserialize)]
    struct Header {
        version: u64,
    }
    match serde_json::from_slice(content) {
        Ok(Header { version: VERSION }) => serde_json::from_slice::<Stored>(content)
            .map_or(Read::Damaged, |stored| Read::States(stored.states)),
        Ok(Header { version }) if version > VERSION => Read::Newer,
        _ => Read::Damaged,
    }
}

fn put_aside(path: &Path) {
    let aside = path.with_extension("json.damaged");
    let moved = fs::rename(path, &aside);
    tracing::error!(
        target: "cave_home_helpers",
        "what your switches, numbers and timers were set to could not be read — they begin as if \
         they were new{}",
        match moved {
            Ok(()) => format!(", and the damaged file is `{}` now", aside.display()),
            Err(error) => format!(" ({error})"),
        }
    );
}

/// Have `stored` in the file at `path`: in full, or as it was before.
fn write(path: &Path, stored: &Stored) -> io::Result<()> {
    let mut content = serde_json::to_vec_pretty(stored)?;
    content.push(b'\n');
    let unfinished = path.with_file_name(format!(".{FILE_NAME}.unfinished"));
    match fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&unfinished)?;
    let written = file
        .write_all(&content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&unfinished, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    path.parent()
        .map_or(Ok(()), |folder| File::open(folder)?.sync_all())
}

#[cfg(test)]
mod tests {
    use super::{FILE_NAME, Memory};
    use crate::kinds::Saved;
    use cave_home_hub::Attributes;
    use std::error::Error;
    use std::fs;

    /// What could not be written is still to be written, and the file of
    /// before is there in full.
    #[test]
    fn a_disk_that_takes_nothing_is_tried_again() -> Result<(), Box<dyn Error>> {
        let name = format!("cave-home-helpers-memory-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder)?;
        let memory = Memory::open(&folder)?;
        let worth = |state: &str| Saved {
            state: state.to_owned(),
            attributes: Attributes::new(),
        };
        let file = || fs::read_to_string(folder.join(FILE_NAME));
        assert!(memory.set("counter.a", worth("one")));
        memory.is_due();
        memory.save()?;
        assert!(file()?.contains("one"));

        // Something stands where the new file is written.
        let place = folder.join(format!(".{FILE_NAME}.unfinished"));
        fs::create_dir(&place)?;
        assert!(memory.set("counter.a", worth("two")));
        memory.is_due();
        assert!(memory.save().is_err());
        assert!(memory.has_more());
        assert!(file()?.contains("one"));
        fs::remove_dir(&place)?;
        memory.save()?;
        assert!(!memory.has_more());
        assert!(file()?.contains("two"));
        // Nothing new is nothing to write.
        assert!(!memory.set("counter.a", worth("two")));
        fs::remove_file(folder.join(FILE_NAME))?;
        memory.save()?;
        assert!(file().is_err());
        fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
