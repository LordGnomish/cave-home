// SPDX-License-Identifier: Apache-2.0
//! What is kept from one start to the next: the certificates of the console,
//! which of the phones that the home follows are on the Wi-Fi, and how a camera
//! was set before somebody turned its privacy on.
//!
//! There is no password and no key in it. It says whom the home follows all the
//! same, so it is for its owner only.

use super::StartError;
use super::address::MacAddress;
use crate::tls::Fingerprint;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The name of the file in the data folder of the home.
pub const FILE_NAME: &str = "unifi.json";

/// The certificate that the home with the data folder `folder` remembers of the
/// console at `place`, which has the port as well: `192.0.2.1:443`. `None` if
/// the home has not talked to it yet.
///
/// # Errors
/// [`StartError::Memory`]: there is a file, and it cannot be used.
pub fn remembered_certificate(
    folder: &Path,
    place: &str,
) -> Result<Option<Fingerprint>, StartError> {
    Memory::open(folder)?.certificate(place)
}

/// How a camera was set before its privacy was turned on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Before {
    pub microphone: u64,
    /// When it recorded, by its own settings.
    pub recording: String,
    /// Whether it went by the settings for all cameras and not by its own.
    #[serde(default)]
    pub is_shared: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    /// By address and port.
    #[serde(default)]
    certificates: BTreeMap<String, String>,
    /// By MAC address, those that the home follows. A phone that has left may
    /// be listed as if it were plugged in, so it has to be known that it never
    /// is.
    #[serde(default)]
    wireless: BTreeSet<String>,
    /// By the MAC address of the camera.
    #[serde(default)]
    before_privacy: BTreeMap<String, Before>,
}

/// The file, and what is in it.
pub struct Memory {
    path: PathBuf,
    kept: Mutex<Kept>,
    /// What the file holds. Held while it is written.
    written: Mutex<Kept>,
}

impl Memory {
    /// Read the file in `folder`. If there is none, nothing is known yet.
    ///
    /// # Errors
    /// [`StartError::Memory`]: it is there and cannot be used. Without it the
    /// certificate of any console would be taken for the right one.
    pub fn open(folder: &Path) -> Result<Self, StartError> {
        let path = folder.join(FILE_NAME);
        let unusable = |reason: io::Error| StartError::Memory {
            path: path.clone(),
            reason,
        };
        let kept: Kept = match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text).map_err(|error| unusable(error.into()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Kept::default(),
            Err(error) => return Err(unusable(error)),
        };
        Ok(Self {
            path,
            written: Mutex::new(kept.clone()),
            kept: Mutex::new(kept),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The certificate of the console at `address`.
    ///
    /// # Errors
    /// [`StartError::Memory`]: what is there is none.
    pub fn certificate(&self, address: &str) -> Result<Option<Fingerprint>, StartError> {
        let text = self.kept.lock().certificates.get(address).cloned();
        let found = text.map(|text| text.parse::<Fingerprint>()).transpose();
        found.map_err(|error| StartError::Memory {
            path: self.path.clone(),
            reason: io::Error::other(error),
        })
    }

    pub fn remember_certificate(&self, address: &str, certificate: Fingerprint) {
        let text = certificate.to_string();
        let mut kept = self.kept.lock();
        kept.certificates.insert(address.to_owned(), text);
    }

    pub fn is_wireless(&self, address: MacAddress) -> bool {
        self.kept.lock().wireless.contains(&address.to_string())
    }

    /// Returns whether that is new.
    pub fn remember_wireless(&self, address: MacAddress) -> bool {
        self.kept.lock().wireless.insert(address.to_string())
    }

    /// Forget all but `followed`: the home follows nobody else any more.
    pub fn keep_wireless(&self, followed: &BTreeSet<MacAddress>) {
        let followed: BTreeSet<String> = followed.iter().map(ToString::to_string).collect();
        let mut kept = self.kept.lock();
        kept.wireless.retain(|address| followed.contains(address));
    }

    pub fn before_privacy(&self, camera: &str) -> Option<Before> {
        self.kept.lock().before_privacy.get(camera).cloned()
    }

    pub fn remember_before_privacy(&self, camera: &str, before: Before) {
        let mut kept = self.kept.lock();
        kept.before_privacy.insert(camera.to_owned(), before);
    }

    /// Write what is new, if there is something. It waits for the disk.
    pub fn save(&self) {
        let mut written = self.written.lock();
        let kept = self.kept.lock().clone();
        if *written == kept {
            return;
        }
        match self.write(&kept) {
            Ok(()) => *written = kept,
            Err(error) => tracing::warn!(
                target: "cave_home_unifi",
                "what your home has to remember of your UniFi console cannot be saved in `{}` \
                 ({error}) — make room on the disk, and make the folder writable for cave-home",
                self.path.display()
            ),
        }
    }

    /// Under another name first, and that is brought to the disk before it takes
    /// the place of the one of before: there is always a whole one, also when the
    /// power fails.
    fn write(&self, kept: &Kept) -> io::Result<()> {
        let mut text = serde_json::to_vec_pretty(kept)?;
        text.push(b'\n');
        let new = self.path.with_extension("json.new");
        // One may be left from a hub that has lost its power.
        match std::fs::remove_file(&new) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = cave_home_files::create(&new)?;
        let written = file
            .write_all(&text)
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::rename(&new, &self.path));
        if written.is_err() {
            let _ = std::fs::remove_file(&new);
            return written;
        }
        // The new name is on the disk as well.
        let folder = self.path.parent().unwrap_or_else(|| Path::new("."));
        File::open(folder)?.sync_all()
    }
}
