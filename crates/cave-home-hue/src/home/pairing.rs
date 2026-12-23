// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/util.py (create_app_key)
// Source: home-assistant-libs/aiohue@v4.8.1 aiohue/discovery.py (is_hue_bridge, is_v2_bridge)
//! Making a bridge and the home known to each other.
//!
//! A person presses the button on the bridge, and the bridge then gives the
//! home a key. The key, the address of the bridge and what its certificate is
//! told by are in the file [`FILE_NAME`] of the data folder, which only its
//! owner can read. Each further bridge has a file of its own beside it, with
//! its id in the name. A file is written in full under another name first, so
//! that it is there in full or not at all.

use super::words::Language;
use crate::discovery::BridgeConfig;
use crate::errors::{HueError, HueResult, from_hue_error};
use crate::tls::{BridgeCertificate, Fingerprint};
use crate::util::bridge_id;
use crate::v2::controllers::base::V2Request;
use crate::v2::transport::{ReqwestTransport, base_url};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, Permissions};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

/// The name of the file in the data folder, for the bridge that was paired
/// first.
pub const FILE_NAME: &str = "hue-bridge.json";

/// What the file of a further bridge begins and ends with, around its id.
const FURTHER: (&str, &str) = ("hue-bridge-", ".json");

/// What a file is called from then on that could not be used, behind its name.
const DAMAGED: &str = ".damaged";

/// The version of the file, and the only one so far.
const VERSION: u64 = 1;

/// What the bridge calls the home in its list of apps.
const DEVICE_TYPE: &str = "cave-home#hub";

/// A bridge that has given the home a key.
#[derive(Clone, PartialEq, Eq)]
pub struct PairedBridge {
    host: String,
    bridge_id: String,
    application_key: String,
    certificate: Fingerprint,
}

/// Without the key.
impl fmt::Debug for PairedBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairedBridge")
            .field("host", &self.host)
            .field("bridge_id", &self.bridge_id)
            .finish_non_exhaustive()
    }
}

/// Why the bridge and the home do not know each other yet.
///
/// [`message`](Self::message) is for the person who stands at the bridge; the
/// other text is for the log.
#[derive(Debug, Error)]
pub enum PairingError {
    #[error("there is no answer from that address")]
    NotFound,
    #[error("what is at that address is no Hue bridge")]
    NotABridge,
    #[error("the Hue bridge does not have the second version of the interface")]
    TooOld,
    #[error("the button of the Hue bridge has not been pressed")]
    ButtonNotPressed,
    #[error("the Hue bridge gave no answer that can be used")]
    NoAnswer,
    #[error("the pairing cannot be saved: {reason}")]
    NotSaved { reason: io::Error },
}

impl PairingError {
    /// What is the matter and what to do about it.
    #[must_use]
    pub const fn message(&self, language: Language) -> &'static str {
        language.of(match self {
            Self::NotFound => [
                "Your Hue bridge does not answer. Check that it has power and is connected to \
                 your home network, and that the address is right.",
                "Deine Hue Bridge antwortet nicht. Prüfe, ob sie Strom hat und mit deinem \
                 Heimnetz verbunden ist und ob die Adresse stimmt.",
                "Hue Bridge yanıt vermiyor. Elektriği var mı, ev ağına bağlı mı ve adres doğru \
                 mu, kontrol et.",
            ],
            Self::NotABridge => [
                "There is another device at this address. Look up the address of your bridge in \
                 the Hue app and try again.",
                "Unter dieser Adresse ist ein anderes Gerät. Sieh in der Hue-App nach der Adresse \
                 deiner Bridge und versuche es noch einmal.",
                "Bu adreste başka bir cihaz var. Hue uygulamasından Bridge'inin adresine bak ve \
                 yeniden dene.",
            ],
            Self::TooOld => [
                "This Hue bridge is too old or needs an update. Look for an update in the Hue \
                 app. A round bridge cannot be used.",
                "Diese Hue Bridge ist zu alt oder braucht ein Update. Suche in der Hue-App nach \
                 einem Update. Eine runde Bridge kann nicht verwendet werden.",
                "Bu Hue Bridge çok eski ya da güncellenmesi gerekiyor. Hue uygulamasında \
                 güncelleme ara. Yuvarlak Bridge kullanılamaz.",
            ],
            Self::ButtonNotPressed => [
                "The button has not been pressed yet. Press the big button on your Hue bridge \
                 and try again within half a minute.",
                "Der Knopf wurde noch nicht gedrückt. Drücke den großen Knopf auf deiner Hue \
                 Bridge und versuche es innerhalb einer halben Minute noch einmal.",
                "Düğmeye henüz basılmadı. Hue Bridge'in üstündeki büyük düğmeye bas ve yarım \
                 dakika içinde yeniden dene.",
            ],
            Self::NoAnswer => [
                "Your Hue bridge could not do that just now. Wait a moment and try again.",
                "Deine Hue Bridge konnte das gerade nicht. Warte einen Moment und versuche es \
                 noch einmal.",
                "Hue Bridge bunu şu anda yapamadı. Biraz bekle ve yeniden dene.",
            ],
            Self::NotSaved { .. } => [
                "Your hub could not save the connection to the bridge. Check that it has free \
                 space and try again.",
                "Dein Hub konnte die Verbindung zur Bridge nicht speichern. Prüfe, ob er noch \
                 freien Speicherplatz hat, und versuche es noch einmal.",
                "Hub'ın Bridge bağlantısını kaydedemedi. Boş yeri var mı, kontrol et ve yeniden \
                 dene.",
            ],
        })
    }
}

/// Why there is no bridge to be had from the data folder.
#[derive(Debug, Error)]
pub enum StoredError {
    #[error("no Hue bridge has been paired yet")]
    NotPaired,
    #[error("the Hue bridge in `{}` cannot be read ({reason})", path.display())]
    Unreadable { path: PathBuf, reason: io::Error },
    #[error("the Hue bridge in `{}` is damaged — pair the bridge again", path.display())]
    Damaged { path: PathBuf },
    #[error("the Hue bridge in `{}` was saved by a newer version of cave-home", path.display())]
    Newer { path: PathBuf },
}

impl StoredError {
    /// What is the matter and what to do about it.
    #[must_use]
    pub const fn message(&self, language: Language) -> &'static str {
        language.of(match self {
            Self::NotPaired => [
                "There is no Hue bridge in your home yet. Add it and press its button when you \
                 are asked to.",
                "In deinem Zuhause gibt es noch keine Hue Bridge. Füge sie hinzu und drücke ihren \
                 Knopf, wenn du darum gebeten wirst.",
                "Evinde henüz bir Hue Bridge yok. Onu ekle ve istendiğinde düğmesine bas.",
            ],
            Self::Unreadable { .. } => [
                "Your hub cannot look up which Hue bridge you added. Restart the hub. If that \
                 does not help, add the bridge again.",
                "Dein Hub kann nicht nachsehen, welche Hue Bridge du hinzugefügt hast. Starte den \
                 Hub neu. Hilft das nicht, füge die Bridge neu hinzu.",
                "Hub'ın hangi Hue Bridge'i eklediğine bakamıyor. Hub'ı yeniden başlat. İşe \
                 yaramazsa Bridge'i yeniden ekle.",
            ],
            Self::Damaged { .. } => [
                "Your hub has lost what it knew about your Hue bridge. Add the bridge again; the \
                 names of your lamps stay.",
                "Dein Hub hat vergessen, was er über deine Hue Bridge wusste. Füge die Bridge neu \
                 hinzu; die Namen deiner Lampen bleiben.",
                "Hub'ın Hue Bridge hakkında bildiklerini kaybetti. Bridge'i yeniden ekle; \
                 lambalarının adları kalır.",
            ],
            Self::Newer { .. } => [
                "Your Hue bridge was added by a newer version of your hub. Update the hub, or add \
                 the bridge again.",
                "Deine Hue Bridge wurde mit einer neueren Version deines Hubs hinzugefügt. \
                 Aktualisiere den Hub oder füge die Bridge neu hinzu.",
                "Hue Bridge, hub'ının daha yeni bir sürümüyle eklendi. Hub'ı güncelle ya da \
                 Bridge'i yeniden ekle.",
            ],
        })
    }
}

/// What is in the file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u64,
    host: String,
    bridge_id: String,
    application_key: String,
    certificate: String,
}

impl PairedBridge {
    /// Ask the bridge at `host` for a key and keep it in the folder
    /// `data_dir`, beside the other bridges there are. One that is paired once
    /// more has its new key in the place of the one before.
    ///
    /// A damaged file with the name that the bridge needs is not written over:
    /// its name has `.damaged` at the end from then on.
    ///
    /// `host` is an address, or a name, with a port if it is not the usual
    /// one. The bridge gives a key for a short time after its button has been
    /// pressed; until then this is [`PairingError::ButtonNotPressed`] and can
    /// be tried again.
    ///
    /// # Errors
    /// Nothing has changed, neither at the bridge nor in the folder; except
    /// for a disk that fails just when the key has come.
    pub async fn pair(data_dir: &Path, host: &str) -> Result<Self, PairingError> {
        let certificate = BridgeCertificate::first();
        let bridge =
            ReqwestTransport::new(host, "", &certificate).map_err(|_| PairingError::NotFound)?;
        let About { bridge_id, is_new } = about(&bridge).await?;
        if !is_new {
            return Err(PairingError::TooOld);
        }

        // Before the key is asked for: one that cannot be kept is lost.
        let folder = data_dir.to_owned();
        in_background(move || create_unfinished(&folder).map(drop)).await?;
        let leave = |error| {
            let _ = fs::remove_file(unfinished(data_dir));
            error
        };
        let application_key = ask_for_key(&bridge).await.map_err(leave)?;
        let certificate = certificate
            .fingerprint()
            .ok_or_else(|| leave(PairingError::NoAnswer))?;
        let paired = Self {
            host: host.trim().to_owned(),
            bridge_id,
            application_key,
            certificate,
        };
        paired.keep(data_dir).await?;
        Ok(paired)
    }

    /// The bridge that was paired first.
    ///
    /// # Errors
    /// There is none, or the file cannot be used. It has not been changed then.
    pub fn load(data_dir: &Path) -> Result<Self, StoredError> {
        Self::load_from(&data_dir.join(FILE_NAME))
    }

    /// All bridges that were paired, the first one before the others, and what
    /// is the matter with each file that cannot be used.
    #[must_use]
    pub fn all(data_dir: &Path) -> Vec<Result<Self, StoredError>> {
        let mut known = BTreeSet::new();
        let mut all = Vec::new();
        for (_, read) in files(data_dir) {
            match read {
                Err(StoredError::NotPaired) => {}
                // Each bridge is there once.
                Ok(paired) if !known.insert(paired.bridge_id.clone()) => {}
                read => all.push(read),
            }
        }
        all
    }

    /// Leave nothing of this bridge in the folder `data_dir`. The bridge itself
    /// is not told: it lists the home among its apps until somebody removes it
    /// there.
    ///
    /// # Errors
    /// The disk refuses.
    pub fn forget(&self, data_dir: &Path) -> io::Result<()> {
        for path in self.places(data_dir) {
            fs::remove_file(path)?;
        }
        File::open(data_dir)?.sync_all()
    }

    /// Whether the bridge is at the address `host` and still takes the key.
    pub async fn is_known_at(&self, host: &str) -> bool {
        let Ok((transport, _)) = self.at(host.to_owned()).transport() else {
            return false;
        };
        transport.get("resource/bridge").await.is_ok()
    }

    /// The files in the folder `data_dir` that are about this bridge.
    fn places(&self, data_dir: &Path) -> Vec<PathBuf> {
        let files = files(data_dir).into_iter();
        let mine = files.filter(|(_, read)| {
            let there = read.as_ref().ok();
            there.is_some_and(|there| there.bridge_id == self.bridge_id)
        });
        mine.map(|(path, _)| path).collect()
    }

    fn load_from(path: &Path) -> Result<Self, StoredError> {
        let path = path.to_owned();
        let unreadable = |reason: io::Error| {
            if reason.kind() == ErrorKind::NotFound {
                StoredError::NotPaired
            } else {
                let path = path.clone();
                StoredError::Unreadable { path, reason }
            }
        };
        let found = fs::metadata(&path).map_err(unreadable)?;
        let damaged = || StoredError::Damaged { path: path.clone() };
        if !found.is_file() {
            return Err(damaged());
        }
        if found.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(&path, Permissions::from_mode(0o600)).map_err(unreadable)?;
        }
        let content: Value =
            serde_json::from_slice(&fs::read(&path).map_err(unreadable)?).map_err(|_| damaged())?;
        if content["version"]
            .as_u64()
            .is_some_and(|version| version > VERSION)
        {
            return Err(StoredError::Newer { path });
        }
        let stored: Stored = serde_json::from_value(content).map_err(|_| damaged())?;
        Self::from_stored(stored).ok_or_else(damaged)
    }

    fn from_stored(stored: Stored) -> Option<Self> {
        let is_good = stored.version == VERSION
            && base_url(&stored.host).is_ok()
            && is_key(&stored.application_key);
        is_good.then_some(())?;
        Some(Self {
            certificate: stored.certificate.parse().ok()?,
            host: stored.host,
            bridge_id: stored.bridge_id,
            application_key: stored.application_key,
        })
    }

    fn to_stored(&self) -> Stored {
        Stored {
            version: VERSION,
            host: self.host.clone(),
            bridge_id: self.bridge_id.clone(),
            application_key: self.application_key.clone(),
            certificate: self.certificate.to_string(),
        }
    }

    /// The address of the bridge.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The id of the bridge, 12 small hexadecimal digits.
    #[must_use]
    pub fn bridge_id(&self) -> &str {
        &self.bridge_id
    }

    /// The same bridge at the address `host`.
    pub(super) fn at(&self, host: String) -> Self {
        Self {
            host,
            ..self.clone()
        }
    }

    /// Keep its address in the folder `data_dir`, if the bridge is still there
    /// and has not been paired once more.
    pub(super) async fn keep_address(&self, data_dir: &Path) -> Result<(), PairingError> {
        let (folder, bridge) = (data_dir.to_owned(), self.clone());
        in_background(move || {
            for path in bridge.places(&folder) {
                let there = Self::load_from(&path);
                if there.is_ok_and(|there| there.at(bridge.host.clone()) == bridge) {
                    save(&folder, &path, &bridge.to_stored())?;
                }
            }
            Ok(())
        })
        .await
    }

    /// Keep it in the folder `data_dir`: in its own place if it has one, in the
    /// first one if that is free, or in a new one.
    async fn keep(&self, data_dir: &Path) -> Result<(), PairingError> {
        let (folder, bridge) = (data_dir.to_owned(), self.clone());
        in_background(move || {
            let stored = bridge.to_stored();
            if let Some(path) = bridge.places(&folder).first() {
                return save(&folder, path, &stored);
            }
            let first = folder.join(FILE_NAME);
            let path = match Self::load_from(&first) {
                Err(StoredError::NotPaired | StoredError::Damaged { .. }) => first,
                _ => folder.join(format!("{}{}{}", FURTHER.0, bridge.bridge_id, FURTHER.1)),
            };
            set_aside(&path)?;
            save(&folder, &path, &stored)
        })
        .await
    }

    /// The way to the bridge, and what says whether it is still the same one.
    pub(super) fn transport(&self) -> HueResult<(ReqwestTransport, Arc<BridgeCertificate>)> {
        let certificate = BridgeCertificate::known(self.certificate);
        let transport = ReqwestTransport::new(&self.host, &self.application_key, &certificate)?;
        Ok((transport, certificate))
    }
}

/// What a bridge says about itself to everybody.
pub struct About {
    pub bridge_id: String,
    /// Whether it has the second version of the interface.
    pub is_new: bool,
}

/// What is at the address `host`, if it is a bridge.
pub async fn look_at(host: &str) -> Result<About, PairingError> {
    let certificate = BridgeCertificate::first();
    let bridge = ReqwestTransport::new(host, "", &certificate);
    about(&bridge.map_err(|_| PairingError::NotFound)?).await
}

async fn about(bridge: &ReqwestTransport) -> Result<About, PairingError> {
    let (_, text) = bridge
        .exchange(Method::GET, "api/config", None)
        .await
        .map_err(|_| PairingError::NotFound)?;
    let config: BridgeConfig = serde_json::from_str(&text).map_err(|_| PairingError::NotABridge)?;
    let bridge_id = bridge_id(&config.bridge_id).ok_or(PairingError::NotABridge)?;
    // One that has the second version of the interface wants a key for it.
    let is_new = match bridge.status(Method::GET, "clip/v2/resource").await {
        Ok(403) => true,
        Ok(429 | 500..) | Err(_) => return Err(PairingError::NoAnswer),
        Ok(_) => false,
    };
    Ok(About { bridge_id, is_new })
}

async fn ask_for_key(bridge: &ReqwestTransport) -> Result<String, PairingError> {
    let body = json!({ "devicetype": DEVICE_TYPE });
    let answer = bridge.exchange(Method::POST, "api", Some(body)).await;
    let (_, text) = answer.map_err(|_| PairingError::NoAnswer)?;
    let answer: Value = serde_json::from_str(&text).unwrap_or_default();
    let error = &answer[0]["error"];
    let description = error["description"].as_str().unwrap_or_default();
    if let HueError::LinkButtonNotPressed(_) = from_hue_error(error["type"].as_i64(), description) {
        return Err(PairingError::ButtonNotPressed);
    }
    answer[0]["success"]["username"]
        .as_str()
        .filter(|key| is_key(key))
        .map(str::to_owned)
        .ok_or(PairingError::NoAnswer)
}

/// Whether `text` can be sent as a key.
fn is_key(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Do something with the disk without keeping others waiting.
async fn in_background(
    work: impl FnOnce() -> io::Result<()> + Send + 'static,
) -> Result<(), PairingError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)
        .and_then(std::convert::identity)
        .map_err(|reason| PairingError::NotSaved { reason })
}

/// The name the file has while it is written.
fn unfinished(folder: &Path) -> PathBuf {
    folder.join(format!(".{FILE_NAME}.unfinished"))
}

/// A new, empty file under that name, for its owner only, in a folder that is
/// made if it is missing. What an interrupted write has left is removed.
fn create_unfinished(folder: &Path) -> io::Result<File> {
    cave_home_files::create_folder(folder)?;
    let path = unfinished(folder);
    match fs::remove_file(&path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    cave_home_files::create(&path)
}

/// The files about bridges in `folder`, the first one before the others, and
/// what is in them. A folder that cannot be read counts as such a file.
fn files(folder: &Path) -> Vec<(PathBuf, Result<PairedBridge, StoredError>)> {
    let names = || -> io::Result<BTreeSet<PathBuf>> {
        let mut paths = BTreeSet::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let is_one = name
                .to_str()
                .is_some_and(|name| name.starts_with(FURTHER.0) && name.ends_with(FURTHER.1));
            if is_one {
                paths.insert(entry.path());
            }
        }
        Ok(paths)
    };
    let mut paths = vec![folder.join(FILE_NAME)];
    let mut unreadable = None;
    match names() {
        Ok(further) => paths.extend(further),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(reason) => {
            let path = folder.to_owned();
            let error = StoredError::Unreadable {
                path: path.clone(),
                reason,
            };
            unreadable = Some((path, Err(error)));
        }
    }
    let read = paths.into_iter().map(|path| {
        let read = PairedBridge::load_from(&path);
        (path, read)
    });
    read.chain(unreadable).collect()
}

/// Give what is at `path`, if there is anything, another name.
fn set_aside(path: &Path) -> io::Result<()> {
    let mut aside = path.as_os_str().to_owned();
    aside.push(DAMAGED);
    match fs::rename(path, aside) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Write `stored` to `path`, which is in `folder`.
fn save(folder: &Path, path: &Path, stored: &Stored) -> io::Result<()> {
    let mut content = serde_json::to_vec_pretty(stored)?;
    content.push(b'\n');
    let mut file = create_unfinished(folder)?;
    let written = file
        .write_all(&content)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(unfinished(folder), path));
    if let Err(error) = written {
        let _ = fs::remove_file(unfinished(folder));
        return Err(error);
    }
    // The new name is on the disk as well.
    File::open(folder)?.sync_all()
}
