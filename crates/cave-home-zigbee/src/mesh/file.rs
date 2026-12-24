// SPDX-License-Identifier: Apache-2.0
//! What a network keeps in the data folder: itself, and its devices.
//!
//! Both files belong to their owner alone, because whoever has the key of the
//! network can listen to it. Nothing here writes the key anywhere else, and it
//! has no text form in a log.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{Device, MeshError};

/// The name of the file with the network, in the data folder.
pub const NETWORK_FILE: &str = "zigbee-network.json";
/// The name of the file with the devices, in the data folder.
pub const DEVICES_FILE: &str = "zigbee-devices.json";

/// The version of both files.
const VERSION: u32 = 1;

/// The address of a device, which it keeps for ever (IEEE 802.15.4, EUI-64).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Eui64(pub u64);

impl fmt::Display for Eui64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

/// The text is no address.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("an address has 16 digits from 0 to f")]
pub struct NoAddress;

impl FromStr for Eui64 {
    type Err = NoAddress;

    /// Sixteen digits, with or without `0x` in front of them and `:` or `-`
    /// between them.
    fn from_str(text: &str) -> Result<Self, NoAddress> {
        let digits: String = text
            .trim()
            .trim_start_matches("0x")
            .chars()
            .filter(|sign| !matches!(sign, ':' | '-'))
            .collect();
        if digits.len() != 16 || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return Err(NoAddress);
        }
        u64::from_str_radix(&digits, 16)
            .map(Self)
            .map_err(|_| NoAddress)
    }
}

impl Serialize for Eui64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Eui64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(D::Error::custom)
    }
}

/// A key of 128 bits.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Key(pub [u8; 16]);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let number = u128::from_be_bytes(self.0);
        serializer.collect_str(&format_args!("{number:032x}"))
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        // The text must not get into the error.
        if text.len() != 32 {
            return Err(D::Error::custom("a key has 32 digits"));
        }
        u128::from_str_radix(&text, 16)
            .map(|number| Self(number.to_be_bytes()))
            .map_err(|_| D::Error::custom("a key has digits from 0 to f"))
    }
}

/// A network, as it was formed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StoredNetwork {
    /// The stick that formed it.
    pub stick: Eui64,
    pub pan_id: u16,
    pub extended_pan_id: Eui64,
    pub channel: u8,
    pub network_key: Key,
    /// How many messages the stick had encrypted when it was asked last. If it
    /// has forgotten its network, it has to go on with a higher number:
    /// devices do not take a message with a number they have seen.
    pub frame_counter: u32,
}

#[derive(Serialize, Deserialize)]
struct Versioned<T> {
    version: u32,
    #[serde(flatten)]
    content: T,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Devices {
    pub devices: Vec<Device>,
    /// Those that are not in the network any more, for whatever is still known
    /// of them elsewhere. With the time, in seconds since 1970, for one that was
    /// lost with its network and may be added again; without for one that
    /// somebody has removed.
    #[serde(default)]
    pub gone: BTreeMap<Eui64, Option<u64>>,
}

/// The data folder of a network.
#[derive(Clone, Debug)]
pub struct Folder(PathBuf);

impl Folder {
    pub const fn new(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn network_file(&self) -> PathBuf {
        self.0.join(NETWORK_FILE)
    }

    /// The network that is kept there. `None` if there is none yet.
    pub fn network(&self) -> Result<Option<StoredNetwork>, MeshError> {
        read(&self.network_file())
    }

    pub fn save_network(&self, network: &StoredNetwork) -> Result<(), MeshError> {
        self.write(NETWORK_FILE, network)
    }

    pub fn devices(&self) -> Result<Devices, MeshError> {
        let devices: Option<Devices> = read(&self.0.join(DEVICES_FILE))?;
        Ok(devices.unwrap_or_default())
    }

    pub fn save_devices(&self, devices: &Devices) -> Result<(), MeshError> {
        self.write(DEVICES_FILE, devices)
    }

    fn write<T: Serialize>(&self, name: &str, content: &T) -> Result<(), MeshError> {
        let path = self.0.join(name);
        let written = (|| {
            let content = Versioned {
                version: VERSION,
                content,
            };
            let mut text = serde_json::to_vec_pretty(&content)?;
            text.push(b'\n');
            fs::create_dir_all(&self.0)?;
            replace(&self.0, &path, &text)
        })();
        written.map_err(|reason| MeshError::NotSaved { path, reason })
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, MeshError> {
    let text = match fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(reason) => {
            return Err(MeshError::Unreadable {
                path: path.to_owned(),
                reason,
            });
        }
    };
    // What is wrong with it is not told: the text around it may be a key.
    let damaged = || MeshError::Damaged {
        path: path.to_owned(),
    };
    let kept: Versioned<T> = serde_json::from_slice(&text).map_err(|_| damaged())?;
    if kept.version == VERSION {
        Ok(Some(kept.content))
    } else {
        Err(damaged())
    }
}

/// Have `text` in the file `path`, or what was in it before, and never a part
/// of it. The file is its owner's alone from the first moment on.
fn replace(folder: &Path, path: &Path, text: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    // From an attempt that was cut short, and with whatever rights it has.
    match fs::remove_file(&new) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(text)?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    File::open(folder)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_no_text_but_that_in_its_file() -> Result<(), serde_json::Error> {
        let network = StoredNetwork {
            stick: Eui64(1),
            pan_id: 2,
            extended_pan_id: Eui64(3),
            channel: 15,
            network_key: Key([0xa5; 16]),
            frame_counter: 0,
        };
        let shown = format!("{network:?} {network:#?}").to_lowercase();
        assert!(!shown.contains("a5") && !shown.contains("165"), "{shown}");
        let text = serde_json::to_string(&network)?;
        assert!(text.contains(&"a5".repeat(16)));
        assert_eq!(serde_json::from_str::<StoredNetwork>(&text)?, network);

        // Nor in the error about a key that is none.
        let short = text.replace(&"a5".repeat(16), &"a5".repeat(15));
        let wrong = text.replace(&"a5".repeat(16), &"g5".repeat(16));
        for text in [short, wrong] {
            let error = serde_json::from_str::<StoredNetwork>(&text).err();
            let error = error.map(|error| error.to_string()).unwrap_or_default();
            assert!(error.contains("a key has"), "{error}");
            assert!(!error.contains("5a5") && !error.contains("g5"), "{error}");
        }
        Ok(())
    }

    /// Nobody makes a folder writable that is.
    #[test]
    fn what_to_do_goes_by_why_it_cannot_be_saved() {
        use io::ErrorKind::{PermissionDenied, QuotaExceeded, StorageFull};
        for (kind, advice) in [
            (StorageFull, "make room on the disk"),
            (QuotaExceeded, "make room on the disk"),
            (
                PermissionDenied,
                "make the data folder writable for cave-home",
            ),
        ] {
            let path = PathBuf::from("/var/lib/cave-home/zigbee.json");
            let reason = io::Error::from(kind);
            let said = MeshError::NotSaved { path, reason }.to_string();
            assert!(said.ends_with(&format!(" — {advice}")), "{said}");
        }
    }
}
