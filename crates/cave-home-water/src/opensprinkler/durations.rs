// SPDX-License-Identifier: Apache-2.0
//! How long a station runs when somebody opens it. The controller has no place
//! for that, so the home keeps it, in a small file.

use super::LOG;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

/// The form of the file.
const VERSION: u32 = 1;

/// The most a file has. That of a large garden is a hundredth of it.
const MOST: u64 = 1024 * 1024;

/// In minutes, for a station that nobody has set.
const USUAL: u16 = 10;

/// In minutes: the longest run a controller takes, 18 hours.
pub const LONGEST: u16 = 1080;

#[derive(Default, Serialize, Deserialize)]
struct Content {
    version: u32,
    /// By the unique id of the station.
    minutes: BTreeMap<String, u16>,
}

pub struct Durations {
    /// `None` if they are not kept.
    path: Option<PathBuf>,
    minutes: Mutex<BTreeMap<String, u16>>,
}

impl Durations {
    /// Those in the file at `path`. Without one, or with one that is damaged,
    /// every station has the usual time.
    pub fn open(path: Option<PathBuf>) -> Self {
        let read = path.as_deref().map_or_else(|| Ok(BTreeMap::new()), read);
        let minutes = read.unwrap_or_else(|error| {
            let path = path.as_deref().unwrap_or_else(|| Path::new(""));
            tracing::warn!(
                target: LOG,
                "how long your stations run cannot be read in `{}` ({error}) — each of them has \
                 {USUAL} minutes again",
                path.display()
            );
            BTreeMap::new()
        });
        Self {
            path,
            minutes: Mutex::new(minutes),
        }
    }

    pub fn of(&self, station: &str) -> u16 {
        self.minutes.lock().get(station).copied().unwrap_or(USUAL)
    }

    /// Keep it. It counts also if it cannot be written.
    pub async fn set(&self, station: String, minutes: u16) {
        let content = {
            let mut all = self.minutes.lock();
            all.insert(station, minutes);
            Content {
                version: VERSION,
                minutes: all.clone(),
            }
        };
        let Some(path) = self.path.clone() else {
            return;
        };
        let place = path.clone();
        let saving = tokio::task::spawn_blocking(move || save(&place, &content)).await;
        if let Err(error) = saving.map_err(io::Error::other).and_then(|saved| saved) {
            tracing::warn!(
                target: LOG,
                "how long your stations run could not be saved in `{}` ({error}) — make room on \
                 the disk, and make the folder writable for cave-home",
                path.display()
            );
        }
    }
}

fn read(path: &Path) -> io::Result<BTreeMap<String, u16>> {
    let file = match File::open(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        file => file?,
    };
    let mut text = String::new();
    file.take(MOST).read_to_string(&mut text)?;
    let content: Content = serde_json::from_str(&text)?;
    if content.version != VERSION {
        return Err(io::Error::other("another version has written it"));
    }
    let mut minutes = content.minutes;
    minutes.retain(|_, minutes| (1..=LONGEST).contains(minutes));
    Ok(minutes)
}

/// Write all of it next to the file and put it in its place: there is always a
/// whole one.
fn save(path: &Path, content: &Content) -> io::Result<()> {
    /// Two gardens have one file.
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock();
    let text = serde_json::to_string(content)?;
    let new = path.with_extension("new");
    match std::fs::remove_file(&new) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(new, path)?;
    drop(one);
    Ok(())
}
