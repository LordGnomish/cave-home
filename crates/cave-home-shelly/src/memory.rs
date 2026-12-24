// SPDX-License-Identifier: Apache-2.0
//! The last words of the devices that sleep, in a file: after a restart of the
//! hub they are in the home at once, and not when they wake up next, which may
//! be tomorrow.

use crate::LOG;
use crate::keeper::Known;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, watch};
use tokio::time::sleep;

/// The form of the file.
const VERSION: u32 = 1;

/// The most a file has. That of a house full of sensors is a hundredth of it.
const MOST: u64 = 8 * 1024 * 1024;

/// The most one device has in it. A sensor has a tenth of it.
const LONGEST: usize = 32 * 1024;

/// How long a change waits for the next one before it is written.
const SOON: Duration = Duration::from_secs(1);

/// What is known of one device.
#[derive(Clone, Serialize, Deserialize)]
pub struct Kept {
    /// Where the hub finds it, `None` if it finds the hub.
    pub address: Option<String>,
    /// When it has said something, in seconds since 1970.
    heard: u64,
    pub known: Known,
}

impl Kept {
    pub fn now(address: Option<String>, known: Known) -> Self {
        Self {
            address,
            heard: seconds(),
            known,
        }
    }

    /// How long ago it has said something.
    pub fn age(&self) -> Duration {
        Duration::from_secs(seconds().saturating_sub(self.heard))
    }
}

fn seconds() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    /// By MAC address.
    devices: BTreeMap<String, Kept>,
}

pub struct Memory {
    path: PathBuf,
    devices: Mutex<BTreeMap<String, Kept>>,
    changed: Notify,
}

impl Memory {
    /// What is in the file at `path`. Without one, or with one that is damaged,
    /// nothing is known: the devices will tell.
    pub fn open(path: PathBuf) -> Self {
        let devices = read(&path).unwrap_or_else(|error| {
            tracing::warn!(
                target: LOG,
                "the last words of your battery sensors in `{}` cannot be read ({error}) — they \
                 are in your home again when they wake up",
                path.display()
            );
            BTreeMap::new()
        });
        Self {
            path,
            devices: Mutex::new(devices),
            changed: Notify::new(),
        }
    }

    pub fn all(&self) -> Vec<Kept> {
        self.devices.lock().values().cloned().collect()
    }

    pub fn keep(&self, mac: &str, kept: Kept) {
        // One that says much more than any sensor is not kept, or the file could
        // not be read any more.
        let length = serde_json::to_string(&kept).map_or(usize::MAX, |text| text.len());
        if length > LONGEST {
            return self.forget(mac);
        }
        self.devices.lock().insert(mac.to_owned(), kept);
        self.changed.notify_one();
    }

    pub fn forget(&self, mac: &str) {
        if self.devices.lock().remove(mac).is_some() {
            self.changed.notify_one();
        }
    }

    /// Write what changes soon after it has, until `stopped` says something.
    pub async fn write(&self, mut stopped: watch::Receiver<()>) {
        loop {
            tokio::select! {
                biased;
                _ = stopped.changed() => return,
                () = self.changed.notified() => {}
            }
            tokio::select! {
                biased;
                _ = stopped.changed() => return,
                () = sleep(SOON) => {}
            }
            self.save().await;
        }
    }

    pub async fn save(&self) {
        let devices = self.devices.lock().clone();
        let path = self.path.clone();
        let saving = tokio::task::spawn_blocking(move || save(&path, devices)).await;
        if let Err(error) = saving.map_err(io::Error::other).and_then(|saved| saved) {
            tracing::warn!(
                target: LOG,
                "the last words of your battery sensors could not be saved in `{}` ({error})",
                self.path.display()
            );
        }
    }
}

fn read(path: &Path) -> io::Result<BTreeMap<String, Kept>> {
    let file = match std::fs::File::open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        file => file?,
    };
    let mut text = String::new();
    file.take(MOST).read_to_string(&mut text)?;
    let file: File = serde_json::from_str(&text)?;
    if file.version == VERSION {
        Ok(file.devices)
    } else {
        Err(io::Error::other("another version has written it"))
    }
}

/// Write all of it next to the file and put it in its place: there is always
/// a whole one.
fn save(path: &Path, devices: BTreeMap<String, Kept>) -> io::Result<()> {
    let version = VERSION;
    let text = serde_json::to_string(&File { version, devices })?;
    if u64::try_from(text.len()).map_or(true, |length| length > MOST) {
        return Err(io::Error::other("there are too many of them"));
    }
    // A copy of the home leaves out what has such a name.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let unfinished = path.with_file_name(format!(".{name}.unfinished"));
    // One may be left from a hub that has lost its power.
    match std::fs::remove_file(&unfinished) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&unfinished)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(unfinished, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen2::known::{Info, Known as Later};
    use crate::value::Fields;
    use serde_json::json;

    #[test]
    fn a_device_that_says_too_much_is_not_in_the_file() -> Result<(), &'static str> {
        let said = json!({
            "id": "shellyhtg3-00005e005371", "mac": "00005E005371", "model": "S3SN-0U12A",
            "gen": 3, "ver": "1.4.4", "auth_en": false,
        });
        let info = Info::read(&said).ok_or("no device")?;
        let memory = Memory::open(PathBuf::from("/nowhere/shelly.json"));
        let keep = |length: usize| {
            let part = json!({"rh": 50.0, "note": "x".repeat(length)});
            let status = Fields::from_iter([("humidity:0".to_owned(), part)]);
            let known = Later::new(info.clone(), Fields::new(), status);
            memory.keep(&info.mac, Kept::now(None, Known::Later(known)));
            memory.all().len()
        };
        assert_eq!(keep(100), 1);
        // What it has said before is not how it is now.
        assert_eq!(keep(LONGEST), 0);
        assert_eq!(keep(100), 1);
        Ok(())
    }
}
