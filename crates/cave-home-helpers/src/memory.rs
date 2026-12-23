// SPDX-License-Identifier: Apache-2.0
//! What the helpers are worth, in a file in the data folder of the home.
//!
//! Home Assistant writes this every quarter of an hour and when it stops
//! (`helpers/restore_state.py`, release 2026.5.2). A power failure must not
//! take back what somebody has set, so here it is written a second after a
//! change. As there, something that is not in the configuration any more is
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
use time::{Duration, OffsetDateTime};

/// The file in the data folder of the home.
pub const FILE_NAME: &str = "helpers.json";

const VERSION: u64 = 1;

/// How long something is remembered that nobody has written down any more.
const WEEK: Duration = Duration::days(7);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Remembered {
    #[serde(flatten)]
    worth: Saved,
    /// Since when it is not in the configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gone_since: Option<String>,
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
    /// Whether something is not in the file yet. Held while it is written.
    is_due: Mutex<bool>,
}

impl Memory {
    /// What the file in `folder` says. One that is damaged is put aside: the
    /// home does not wait for it, and every helper begins as if it was new.
    pub fn open(folder: &Path, now: OffsetDateTime) -> Result<Self, HelpersError> {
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
        let is_remembered = |thing: &Remembered| {
            let since = thing.gone_since.as_deref().and_then(value::date_time);
            let since = since.and_then(|(since, offset)| Some(since.assume_offset(offset?)));
            since.is_none_or(|since| now - since < WEEK)
        };
        let kept = states.into_iter().filter(|(_, thing)| is_remembered(thing));
        Ok(Self {
            path,
            states: Mutex::new(kept.collect()),
            is_due: Mutex::new(false),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What `id` was worth.
    pub fn get(&self, id: &str) -> Option<Saved> {
        let states = self.states.lock();
        states.get(id).map(|thing| thing.worth.clone())
    }

    /// `id` is worth this now. Returns whether that is something else than
    /// before.
    pub fn set(&self, id: &str, worth: Saved) -> bool {
        let thing = Remembered {
            worth,
            gone_since: None,
        };
        let mut states = self.states.lock();
        let is_new = states.get(id) != Some(&thing);
        if is_new {
            states.insert(id.to_owned(), thing);
        }
        is_new
    }

    /// Only what is among `ids` is in the configuration since `now`. Returns
    /// whether that is new for something.
    pub fn only(&self, ids: impl Fn(&str) -> bool, now: OffsetDateTime) -> bool {
        let mut is_new = false;
        for (id, thing) in self.states.lock().iter_mut() {
            if !ids(id) && thing.gone_since.is_none() {
                thing.gone_since = Some(iso(now));
                is_new = true;
            }
        }
        is_new
    }

    /// Something is not in the file yet.
    pub fn is_due(&self) {
        *self.is_due.lock() = true;
    }

    /// Whether something is not in the file yet.
    pub fn has_more(&self) -> bool {
        *self.is_due.lock()
    }

    /// Write what is not in the file yet.
    pub fn save(&self) -> io::Result<()> {
        let mut is_due = self.is_due.lock();
        if *is_due {
            let stored = Stored {
                version: VERSION,
                states: self.states.lock().clone(),
            };
            write(&self.path, &stored)?;
            *is_due = false;
        }
        drop(is_due);
        Ok(())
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
        "what your switches, numbers and timers were set to could not be read; they begin as if \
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
