// SPDX-License-Identifier: Apache-2.0
//! What a network keeps in the data folder: its keys, and its devices.
//!
//! Both files belong to their owner alone. The keys are in the first one and
//! nowhere else: not in a log, not in an error, on no page.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{Device, NetworkError};
use crate::security::{Keys, Label};

/// The name of the file with the keys, in the data folder.
pub const NETWORK_FILE: &str = "zwave-network.json";
/// The name of the file with the devices, in the data folder.
pub const DEVICES_FILE: &str = "zwave-devices.json";

/// The version of both files.
const VERSION: u32 = 1;

/// A network: the number that its stick has given it, and its keys.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StoredNetwork {
    pub home_id: u32,
    pub keys: Keys,
    /// The labels of devices that may join as soon as they have power.
    pub expected: Vec<Label>,
}

#[derive(Serialize)]
struct Written<'a, T> {
    version: u32,
    #[serde(flatten)]
    content: &'a T,
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Devices {
    pub devices: Vec<Device>,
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
    pub fn network(&self) -> Result<Option<StoredNetwork>, NetworkError> {
        read(&self.network_file())
    }

    pub fn save_network(&self, network: &StoredNetwork) -> Result<(), NetworkError> {
        self.write(NETWORK_FILE, network)
    }

    pub fn devices(&self) -> Result<Vec<Device>, NetworkError> {
        let kept: Option<Devices> = read(&self.0.join(DEVICES_FILE))?;
        Ok(kept.unwrap_or_default().devices)
    }

    pub fn save_devices(&self, devices: &Devices) -> Result<(), NetworkError> {
        self.write(DEVICES_FILE, devices)
    }

    fn write<T: Serialize>(&self, name: &str, content: &T) -> Result<(), NetworkError> {
        let path = self.0.join(name);
        let written = (|| {
            let mut text = serde_json::to_vec_pretty(&Written {
                version: VERSION,
                content,
            })?;
            text.push(b'\n');
            cave_home_files::create_folder(&self.0)?;
            replace(&self.0, &path, &text)
        })();
        written.map_err(|reason| NetworkError::NotSaved { path, reason })
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, NetworkError> {
    let path = path.to_owned();
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(reason) => return Err(NetworkError::Unreadable { path, reason }),
    };
    // What is wrong with it is not told: the text around it may be a key.
    match serde_json::from_slice(&text) {
        Ok(Version { version: VERSION }) => {}
        Ok(Version { version }) if version > VERSION => return Err(NetworkError::Newer { path }),
        _ => return Err(NetworkError::Damaged { path }),
    }
    serde_json::from_slice(&text)
        .map(Some)
        .map_err(|_| NetworkError::Damaged { path })
}

/// Have `text` in the file `path`, or what was in it before, and never a part
/// of it.
fn replace(folder: &Path, path: &Path, text: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    // From an attempt that was cut short, and with whatever rights it has.
    match fs::remove_file(&new) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&new)?;
    file.write_all(text)?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    File::open(folder)?.sync_all()
}
