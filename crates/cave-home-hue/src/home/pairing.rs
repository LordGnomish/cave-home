// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
// Copyright 2026 cave-home contributors
// Source: home-assistant-libs/aiohue aiohue/util.py (create_app_key)
// Source: home-assistant-libs/aiohue aiohue/discovery.py (is_hue_bridge, is_v2_bridge)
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

/// The same for the names a file has while it is written, when a person pairs
/// the bridge and when the home keeps its new address. Each bridge has its own,
/// because several can move at once, and so has each of the two programs.
const PAIRING: (&str, &str) = (".hue-bridge-", ".json.unfinished");
const MOVING: (&str, &str) = (".hue-bridge-", ".json.moving");

/// The name that earlier versions had for both.
const BEFORE: &str = ".hue-bridge.json.unfinished";

/// The same for the mark that a person has had the home forget the bridge.
const FORGOTTEN: (&str, &str) = ("hue-bridge-", ".forgotten");

/// The same for the mark that a bridge is a part of the home. It stays if the
/// file of the bridge gets lost, and says that there is one missing.
const KNOWN: (&str, &str) = ("hue-bridge-", ".known");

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
        let unfinished = place(data_dir, &bridge_id, PAIRING);
        in_background(move || {
            create_unfinished(&unfinished)?;
            fs::remove_file(unfinished)
        })
        .await?;
        let application_key = ask_for_key(&bridge).await?;
        let certificate = certificate.fingerprint().ok_or(PairingError::NoAnswer)?;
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

    /// Have the home forget this bridge: its files leave the folder `data_dir`,
    /// and then a mark with its id says that its lamps can go. The bridge itself is
    /// not told: it lists the home among its apps until somebody removes it
    /// there.
    ///
    /// # Errors
    /// The disk refuses.
    pub fn forget(&self, data_dir: &Path) -> io::Result<()> {
        for path in self.places(data_dir) {
            fs::remove_file(path)?;
        }
        // The mark comes last: one beside a file is from before the bridge was
        // paired again.
        mark(data_dir, &self.bridge_id)?;
        File::open(data_dir)?.sync_all()
    }

    /// Have the home forget a bridge whose file is lost ([`lost`](Self::lost)).
    /// `digits` are its id, or the last ones of it that somebody knows. With no
    /// other bridge there, all Hue lamps leave the home.
    ///
    /// # Errors
    /// These are no 6 to 16 hexadecimal digits, or the disk refuses.
    pub fn forget_lost(data_dir: &Path, digits: &str) -> io::Result<()> {
        let is_id =
            (6..=16).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !is_id {
            return Err(ErrorKind::InvalidInput.into());
        }
        mark(data_dir, &digits.to_ascii_lowercase())
    }

    /// The ids of the bridges that are a part of the home with its data in
    /// `data_dir` and have lost their files. There is none as long as a file cannot
    /// be used: it may be about any of them.
    #[must_use]
    pub fn lost(data_dir: &Path) -> Vec<String> {
        let there: Result<BTreeSet<String>, StoredError> = Self::all(data_dir)
            .into_iter()
            .map(|read| read.map(|paired| paired.bridge_id))
            .collect();
        let lost = there.map(|there| known(data_dir).difference(&there).cloned().collect());
        lost.unwrap_or_default()
    }

    /// Whether the bridge at the address `host` is this one and still takes the
    /// key. `None` if it gives no answer that says so.
    pub async fn is_known_at(&self, host: &str) -> Option<bool> {
        let (transport, certificate) = self.at(host.to_owned()).transport().ok()?;
        match transport.get("resource/bridge").await {
            Ok(_) => Some(true),
            Err(HueError::Unauthorized(_)) => Some(false),
            Err(_) if certificate.is_other() => Some(false),
            Err(_) => None,
        }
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

    /// The last six digits of its id, which are printed on it.
    #[must_use]
    pub fn digits(&self) -> &str {
        digits(&self.bridge_id)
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
                // Another program can pair it once more at any moment.
                let is_still = || {
                    let there = Self::load_from(&path);
                    there.is_ok_and(|there| there.at(bridge.host.clone()) == bridge)
                };
                let unfinished = place(&folder, &bridge.bridge_id, MOVING);
                save(&unfinished, &path, &bridge.to_stored(), is_still)?;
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
            let first = folder.join(FILE_NAME);
            let path = if let Some(path) = bridge.places(&folder).into_iter().next() {
                path
            } else {
                let path = match Self::load_from(&first) {
                    Err(StoredError::NotPaired | StoredError::Damaged { .. }) => first,
                    _ => place(&folder, &bridge.bridge_id, FURTHER),
                };
                set_aside(&path)?;
                path
            };
            let unfinished = place(&folder, &bridge.bridge_id, PAIRING);
            save(&unfinished, &path, &bridge.to_stored(), || true)?;
            remove(&folder.join(BEFORE))?;
            // It belongs to the home again.
            unmark(&folder, &bridge.bridge_id)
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

/// The last six digits of an id, which are printed on the bridge.
#[must_use]
pub fn digits(bridge_id: &str) -> &str {
    let start = bridge_id.len().saturating_sub(6);
    bridge_id.get(start..).unwrap_or(bridge_id)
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

/// The place in `folder` for the bridge with the id `bridge_id`, with a name
/// that begins and ends as `name` says.
fn place(folder: &Path, bridge_id: &str, name: (&str, &str)) -> PathBuf {
    folder.join(format!("{}{bridge_id}{}", name.0, name.1))
}

/// Remove what is at `path`, if there is anything.
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// A new, empty file at `path`, for its owner only, in a folder that is made if
/// it is missing. What an interrupted write has left there is removed.
fn create_unfinished(path: &Path) -> io::Result<File> {
    if let Some(folder) = path.parent() {
        cave_home_files::create_folder(folder)?;
    }
    remove(path)?;
    cave_home_files::create(path)
}

/// Leave a mark in `folder` that the home has to forget the bridge.
fn mark(folder: &Path, bridge_id: &str) -> io::Result<()> {
    create_unfinished(&place(folder, bridge_id, FORGOTTEN)).map(drop)
}

/// The home has forgotten the bridge, or has it again.
pub fn unmark(folder: &Path, bridge_id: &str) -> io::Result<()> {
    remove(&place(folder, bridge_id, FORGOTTEN))
}

/// Remember that the bridge is a part of the home with its data in `folder`.
pub fn remember(folder: &Path, bridge_id: &str) -> io::Result<()> {
    let path = place(folder, bridge_id, KNOWN);
    match cave_home_files::create(&path) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

/// The bridge is no part of the home any more. `digits` are the last ones of its
/// id, or all of them.
pub fn no_longer_known(folder: &Path, digits: &str) -> io::Result<()> {
    for id in known(folder).iter().filter(|id| id.ends_with(digits)) {
        remove(&place(folder, id, KNOWN))?;
    }
    Ok(())
}

/// The ids of the bridges that are a part of the home with its data in
/// `folder`, also of those whose files are lost.
#[must_use]
pub fn known(folder: &Path) -> BTreeSet<String> {
    ids_of(folder, KNOWN)
}

/// The ids of the bridges that the home with its data in `folder` has to
/// forget, or the last digits of them.
#[must_use]
pub fn marked(folder: &Path) -> BTreeSet<String> {
    ids_of(folder, FORGOTTEN)
}

/// The ids in the names of the files in `folder` that begin and end as `name`
/// says.
fn ids_of(folder: &Path, name: (&str, &str)) -> BTreeSet<String> {
    let paths = named(folder, name).unwrap_or_default();
    let names = paths.iter().filter_map(|path| path.file_name()?.to_str());
    let ids = names.filter_map(|there| {
        let id = there.strip_prefix(name.0)?.strip_suffix(name.1)?;
        Some(id.to_owned())
    });
    ids.collect()
}

/// The files in `folder` with a name that begins and ends as `name` says.
fn named(folder: &Path, name: (&str, &str)) -> io::Result<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let there = entry.file_name();
        let is_one = there
            .to_str()
            .is_some_and(|there| there.starts_with(name.0) && there.ends_with(name.1));
        if is_one {
            paths.insert(entry.path());
        }
    }
    Ok(paths)
}

/// The files about bridges in `folder`, the first one before the others, and
/// what is in them. A folder that cannot be read counts as such a file.
fn files(folder: &Path) -> Vec<(PathBuf, Result<PairedBridge, StoredError>)> {
    let mut paths = vec![folder.join(FILE_NAME)];
    let mut unreadable = None;
    match named(folder, FURTHER) {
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

/// Write `stored` to `path`, by way of `unfinished` in the same folder. What is
/// at `path` stays if it is not to be written any more (`is_still`).
fn save(
    unfinished: &Path,
    path: &Path,
    stored: &Stored,
    is_still: impl Fn() -> bool,
) -> io::Result<()> {
    if !is_still() {
        return Ok(());
    }
    let mut content = serde_json::to_vec_pretty(stored)?;
    content.push(b'\n');
    let mut file = create_unfinished(unfinished)?;
    let written = file.write_all(&content).and_then(|()| file.sync_all());
    let written = written.and_then(|()| {
        if is_still() {
            fs::rename(unfinished, path)
        } else {
            fs::remove_file(unfinished)
        }
    });
    if let Err(error) = written {
        let _ = fs::remove_file(unfinished);
        return Err(error);
    }
    // The new name is on the disk as well.
    path.parent()
        .map_or(Ok(()), |folder| File::open(folder)?.sync_all())
}
