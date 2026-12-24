// SPDX-License-Identifier: Apache-2.0
//! What the hub has to remember for its Matter devices, in one file in the data
//! folder: the key of the home, and the devices that belong to it.
//!
//! The key is made when the file is made, which is at the first start. With it
//! the hub shows its devices that it is their home, and signs the certificate
//! of each new one. Nobody else has it, so there is no way to make it again:
//! **when the file is lost, every device has to be reset and added again.** It
//! belongs into the backup of the hub, and nowhere else: whoever has the file
//! can switch every device in the home, and open its doors.

use crate::cert::Certificate;
use crate::crypto::{Key, KeyPair, PublicKey, random};
use crate::error::{MatterError, Result};
use crate::identity::{Membership, compressed_fabric_id};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// The name of the file in the data folder.
pub const FILE_NAME: &str = "matter-home.json";

const VERSION: u64 = 1;

/// The numbers that members of a home can have (2.5.5): 1 to this.
const HIGHEST_NODE: u64 = 0xFFFF_FFEF_FFFF_FFFF;

/// What goes wrong with the file. The sentences are for the person at the hub.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error(
        "the file `{}` with the key to your Matter devices cannot be read ({reason}) — make it \
         readable for cave-home",
        path.display()
    )]
    Unreadable { path: PathBuf, reason: io::Error },
    /// It is not replaced: with another key every device would have to be added
    /// again.
    #[error(
        "the file `{}` with the key to your Matter devices is damaged — put a saved copy back; \
         without one, delete the file, reset each Matter device and add it again",
        path.display()
    )]
    Damaged { path: PathBuf },
    #[error(
        "the file `{}` with the key to your Matter devices was saved by a newer version of \
         cave-home — start that version",
        path.display()
    )]
    Newer { path: PathBuf },
    #[error(
        "the file `{}` with the key to your Matter devices cannot be saved ({reason}) — make room \
         on the disk, and the folder writable for cave-home",
        path.display()
    )]
    NotSaved { path: PathBuf, reason: io::Error },
    #[error("this computer could not make a key for your home ({0}) — start cave-home again")]
    NoKey(MatterError),
}

/// The home itself: whoever has this can make members.
#[derive(Clone)]
pub struct Authority {
    key: KeyPair,
    root: Certificate,
    fabric: u64,
    /// Which member the hub is.
    hub: u64,
    /// The key all members are given.
    epoch: Key,
}

/// It does not show its keys.
impl fmt::Debug for Authority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Authority").finish_non_exhaustive()
    }
}

/// A number for a member that nobody else has: of so many that no two are the
/// same, also if the file is put back from an old copy.
#[must_use]
pub fn new_node() -> u64 {
    u64::from_le_bytes(random()) % HIGHEST_NODE + 1
}

impl Authority {
    /// A new home.
    ///
    /// # Errors
    /// None that can happen.
    pub fn generate() -> Result<Self> {
        let key = KeyPair::generate();
        Ok(Self {
            root: Certificate::of_home(&key, u64::from_le_bytes(random()))?,
            key,
            // Every number but 0 is a home (2.5.1).
            fabric: u64::from_le_bytes(random()).max(1),
            hub: new_node(),
            epoch: random(),
        })
    }

    #[must_use]
    pub const fn fabric(&self) -> u64 {
        self.fabric
    }

    /// Which member the hub is.
    #[must_use]
    pub const fn hub_node(&self) -> u64 {
        self.hub
    }

    /// The certificate of the home, which every member has.
    #[must_use]
    pub fn root(&self) -> Vec<u8> {
        self.root.to_bytes()
    }

    /// The key every member is given.
    #[must_use]
    pub const fn epoch(&self) -> &Key {
        &self.epoch
    }

    /// A certificate that makes the owner of `key` the member `node`.
    ///
    /// # Errors
    /// None that can happen.
    pub fn certify(&self, node: u64, key: &PublicKey) -> Result<Vec<u8>> {
        let certificate = Certificate::of_member(&self.key, &self.root, self.fabric, node, key)?;
        Ok(certificate.to_bytes())
    }

    /// The hub as a member of the home, with a key for as long as it runs.
    ///
    /// # Errors
    /// None that can happen.
    pub fn hub(&self) -> Result<Membership> {
        let own = KeyPair::generate();
        let certificate = self.certify(self.hub, own.public())?;
        Membership::new(&self.root(), certificate, None, own, &self.epoch)
    }

    /// The name of the home in the network.
    ///
    /// # Errors
    /// None that can happen.
    pub fn home_name(&self) -> Result<u64> {
        let name = compressed_fabric_id(self.key.public(), self.fabric)?;
        Ok(u64::from_be_bytes(name))
    }

    /// What the member `node` calls itself in the network (4.3.2.1).
    ///
    /// # Errors
    /// None that can happen.
    pub fn instance(&self, node: u64) -> Result<String> {
        Ok(format!("{:016X}-{node:016X}", self.home_name()?))
    }
}

/// What the hub remembers of its last session with a device.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Remembered {
    pub id: [u8; 16],
    pub secret: [u8; 32],
}

/// It does not show them.
impl fmt::Debug for Remembered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remembered").finish_non_exhaustive()
    }
}

/// A device that belongs to the home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub node: u64,
    pub maker: u16,
    pub product: u16,
    /// Where it was reached last.
    pub address: Option<SocketAddr>,
    /// The number of the last event it has told us.
    pub last_event: Option<u64>,
    pub last_session: Option<Remembered>,
}

/// Bytes as the file has them.
mod digits {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use std::fmt::Write;

    pub fn serialize<const N: usize, S: Serializer>(
        bytes: &[u8; N],
        to: S,
    ) -> Result<S::Ok, S::Error> {
        to.serialize_str(&text(bytes))
    }

    pub fn deserialize<'de, const N: usize, D: Deserializer<'de>>(
        from: D,
    ) -> Result<[u8; N], D::Error> {
        let bytes = bytes(&String::deserialize(from)?).and_then(|bytes| bytes.try_into().ok());
        bytes.ok_or_else(|| D::Error::custom("not the digits of a key"))
    }

    pub fn text(bytes: &[u8]) -> String {
        bytes.iter().fold(String::new(), |mut text, byte| {
            // Writing to a text does not fail.
            let _ = write!(text, "{byte:02x}");
            text
        })
    }

    pub fn bytes(text: &str) -> Option<Vec<u8>> {
        let digit = |c: &u8| {
            char::from(*c)
                .to_digit(16)
                .and_then(|d| u8::try_from(d).ok())
        };
        let pairs = text.as_bytes().chunks(2).map(|pair| match pair {
            [high, low] => Some(digit(high)? << 4 | digit(low)?),
            _ => None,
        });
        pairs.collect()
    }
}

/// The file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u64,
    #[serde(with = "digits")]
    key: [u8; 32],
    root: String,
    #[serde(with = "digits")]
    fabric: [u8; 8],
    #[serde(with = "digits")]
    hub: [u8; 8],
    #[serde(with = "digits")]
    epoch: [u8; 16],
    devices: Vec<StoredDevice>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredDevice {
    #[serde(with = "digits")]
    node: [u8; 8],
    maker: u16,
    product: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    address: Option<SocketAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_event: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_session: Option<StoredSession>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredSession {
    #[serde(with = "digits")]
    id: [u8; 16],
    #[serde(with = "digits")]
    secret: [u8; 32],
}

/// The file with the key of the home and its devices.
#[derive(Debug)]
pub struct Store {
    folder: PathBuf,
    authority: Authority,
    devices: Vec<Known>,
    is_new: bool,
}

/// What is to be written, which can take a while on a slow disk.
pub(crate) struct Unwritten {
    folder: PathBuf,
    stored: Stored,
}

impl Unwritten {
    /// The error for a file that was not written for this `reason`.
    #[cfg(feature = "hub")]
    pub(crate) fn unwritten(&self, reason: io::Error) -> StoreError {
        let path = self.folder.join(FILE_NAME);
        StoreError::NotSaved { path, reason }
    }

    /// Write everything: to a new file that takes the place of the old one when
    /// it is complete, so that a power cut leaves one of the two.
    pub(crate) fn write(&self) -> std::result::Result<(), StoreError> {
        let path = self.folder.join(FILE_NAME);
        let unfinished = self.folder.join(format!(".{FILE_NAME}.unfinished"));
        let write = || -> io::Result<()> {
            match fs::remove_file(&unfinished) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            let mut content = serde_json::to_vec_pretty(&self.stored)?;
            content.push(b'\n');
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&unfinished)?;
            file.write_all(&content)?;
            file.sync_all()?;
            fs::rename(&unfinished, &path)?;
            // The new name is on the disk as well.
            File::open(&self.folder)?.sync_all()
        };
        write().map_err(|reason| {
            // What is left of it holds the key as well.
            let _ = fs::remove_file(&unfinished);
            StoreError::NotSaved { path, reason }
        })
    }
}

impl Store {
    /// The home in the data folder `folder`. If there is none yet, it is made,
    /// and its key with it.
    ///
    /// # Errors
    /// The file is there and cannot be used. It has not been changed.
    pub fn open(folder: &Path) -> std::result::Result<Self, StoreError> {
        let path = folder.join(FILE_NAME);
        let unreadable = |reason| StoreError::Unreadable {
            path: path.clone(),
            reason,
        };
        let damaged = || StoreError::Damaged { path: path.clone() };
        match fs::metadata(&path) {
            // A link that leads nowhere is there: its disk may be missing.
            Err(error) if error.kind() == ErrorKind::NotFound && !path.is_symlink() => {
                let store = Self {
                    folder: folder.to_owned(),
                    authority: Authority::generate().map_err(StoreError::NoKey)?,
                    devices: Vec::new(),
                    is_new: true,
                };
                store.file().write()?;
                return Ok(store);
            }
            Err(error) => return Err(unreadable(error)),
            // Opening something else, a named pipe say, might wait for ever.
            Ok(found) if !found.is_file() => return Err(damaged()),
            Ok(found) if found.permissions().mode() & 0o077 != 0 => {
                tracing::warn!(
                    target: "cave_home_matter",
                    "other users of this computer could read the key to your Matter devices in \
                     `{}`; now only cave-home can",
                    path.display()
                );
                fs::set_permissions(&path, Permissions::from_mode(0o600)).map_err(unreadable)?;
            }
            Ok(_) => {}
        }
        let content = fs::read(&path).map_err(unreadable)?;
        let value: serde_json::Value = serde_json::from_slice(&content).map_err(|_| damaged())?;
        let version = value.get("version").and_then(serde_json::Value::as_u64);
        if version.is_some_and(|version| version > VERSION) {
            return Err(StoreError::Newer { path });
        }
        let stored: Stored = serde_json::from_value(value).map_err(|_| damaged())?;
        let (authority, devices) = from_stored(&stored).ok_or_else(damaged)?;
        Ok(Self {
            folder: folder.to_owned(),
            authority,
            devices,
            is_new: false,
        })
    }

    /// Whether the home was made just now, and its key with it.
    #[must_use]
    pub const fn is_new(&self) -> bool {
        self.is_new
    }

    #[must_use]
    pub const fn authority(&self) -> &Authority {
        &self.authority
    }

    /// The devices of the home, in the order in which they were added.
    #[must_use]
    pub fn devices(&self) -> &[Known] {
        &self.devices
    }

    /// Remember a device, or what is new about it.
    ///
    /// # Errors
    /// [`StoreError::NotSaved`]: it is known until the hub stops.
    pub fn put(&mut self, device: Known) -> std::result::Result<(), StoreError> {
        if self.note(device) {
            self.file().write()?;
        }
        Ok(())
    }

    /// The same, but nothing is written. Returns whether there is something to
    /// write now.
    pub(crate) fn note(&mut self, device: Known) -> bool {
        match self.devices.iter_mut().find(|one| one.node == device.node) {
            Some(same) if *same == device => return false,
            Some(before) => *before = device,
            None => self.devices.push(device),
        }
        true
    }

    /// Forget a device.
    ///
    /// # Errors
    /// [`StoreError::NotSaved`]: it is forgotten until the hub stops.
    pub fn forget(&mut self, node: u64) -> std::result::Result<(), StoreError> {
        self.strike(node);
        self.file().write()
    }

    /// The same, but nothing is written.
    pub(crate) fn strike(&mut self, node: u64) {
        self.devices.retain(|one| one.node != node);
    }

    /// Everything as it is now, to be written.
    pub(crate) fn file(&self) -> Unwritten {
        Unwritten {
            folder: self.folder.clone(),
            stored: self.to_stored(),
        }
    }

    fn to_stored(&self) -> Stored {
        let device = |one: &Known| StoredDevice {
            node: one.node.to_be_bytes(),
            maker: one.maker,
            product: one.product,
            address: one.address,
            last_event: one.last_event,
            last_session: one.last_session.map(|session| StoredSession {
                id: session.id,
                secret: session.secret,
            }),
        };
        Stored {
            version: VERSION,
            key: self.authority.key.secret(),
            root: digits::text(&self.authority.root()),
            fabric: self.authority.fabric.to_be_bytes(),
            hub: self.authority.hub.to_be_bytes(),
            epoch: self.authority.epoch,
            devices: self.devices.iter().map(device).collect(),
        }
    }
}

/// `None` if something in it is no key, no certificate or no home.
fn from_stored(stored: &Stored) -> Option<(Authority, Vec<Known>)> {
    let authority = Authority {
        key: KeyPair::from_secret(&stored.key).ok()?,
        root: Certificate::from_bytes(&digits::bytes(&stored.root)?).ok()?,
        fabric: u64::from_be_bytes(stored.fabric),
        hub: u64::from_be_bytes(stored.hub),
        epoch: stored.epoch,
    };
    // The key and the certificate belong together, or no device would listen.
    authority.hub().ok()?;
    let device = |one: &StoredDevice| Known {
        node: u64::from_be_bytes(one.node),
        maker: one.maker,
        product: one.product,
        address: one.address,
        last_event: one.last_event,
        last_session: one.last_session.as_ref().map(|session| Remembered {
            id: session.id,
            secret: session.secret,
        }),
    };
    Some((authority, stored.devices.iter().map(device).collect()))
}
