// SPDX-License-Identifier: Apache-2.0
//! Devices with a name and a password of their own, next to the one that all others
//! share ([`crate::sign_in`]).
//!
//! `cave-home device-sign-in add garage` makes one up and shows it once. The list in
//! the data folder has only the SHA-256 of the password: it is 24 characters that
//! nobody has chosen, so that says nothing about it.
//!
//! # Whose a topic is
//!
//! A device is called in its topics what it is called here, and that is what makes
//! them its own ([`List::owner`]):
//!
//! | topic | who has such |
//! |---|---|
//! | `garage/…` | `ESPHome` (`topic_prefix`), Shelly, and whoever can choose |
//! | `cmnd/garage/…`, `stat/garage/…`, `tele/garage/…` | Tasmota with its usual `FullTopic` |
//! | `home/garage/…`, `valetudo/garage/…`, `homie/garage/…`, `nuki/garage/…` | `OpenMQTTGateway`, Valetudo, Nuki |
//! | `homeassistant/<kind>/garage/…` | an announcement |
//! | `tasmota/discovery/<address>/…` | the Tasmota that is called `garage` there |
//!
//! Such a device says and hears nothing else. From the first time on that it signs in
//! with its own password, nobody else says anything there: what is set up with the
//! shared password goes on until somebody has changed it in the device. The program
//! itself is not asked.

use crate::log::log_line;
use cave_home_mqtt::broker::auth::Rights;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use subtle::ConstantTimeEq;
use tokio::sync::Notify;

/// The list in the data folder.
pub const FILE_NAME: &str = "device-sign-ins.json";

/// The number of the form it has.
const VERSION: u64 = 1;

/// The most devices in it, and the largest file that is read.
const MOST: usize = 512;
const LARGEST_FILE: u64 = 256 * 1024;

/// How many groups of four characters a password has.
const GROUPS: usize = 6;

/// The longest name.
const LONGEST_NAME: usize = 32;

/// What stands in front of the name of a device in its topics.
const IN_FRONT: [&str; 7] = ["cmnd", "stat", "tele", "home", "homie", "nuki", "valetudo"];

/// Names that stand for something else at the beginning of a topic, or that many
/// devices listen to.
const TAKEN: [&str; 8] = [
    "config",
    "discovery",
    "homeassistant",
    "shellies",
    "sonoffs",
    "tasmota",
    "tasmotas",
    "zigbee2mqtt",
];

/// Where a Tasmota says what it is, with its hardware address behind it.
const TASMOTA: &str = "tasmota/discovery/";

/// The most hardware addresses that are remembered with what is called so.
const MOST_SEEN: usize = 1024;

/// The longest message in which a Tasmota says what it is.
const LONGEST_ABOUT: usize = 16 * 1024;

/// Where a lock of Nuki listens to what it is to do. Only the home itself tells it.
const FOR_THE_HOME: [&str; 3] = ["lockAction", "lock", "unlock"];

/// One device of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Own {
    /// The SHA-256 of its password.
    hash: [u8; 32],
    /// Whether it has signed in with it.
    is_used: bool,
    /// Its hardware address, if it is one with Tasmota and has said that.
    tasmota: Option<String>,
    /// Whether it still has to connect for the first time with it.
    begins: bool,
}

impl Own {
    /// Whether this hardware address is its own.
    fn has(&self, address: &str) -> bool {
        let known = self.tasmota.as_deref();
        known.is_some_and(|known| known.eq_ignore_ascii_case(address))
    }
}

type Devices = BTreeMap<String, Own>;

#[derive(Default)]
struct State {
    devices: Devices,
    /// Which Tasmota is called what, of those with the shared sign-in, since the home
    /// has started.
    seen: HashMap<String, String>,
}

/// What a command shows of one.
#[derive(Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub is_used: bool,
}

/// The devices with a sign-in of their own.
pub struct OwnSignIns {
    path: PathBuf,
    /// The name in the sign-in that all others share.
    shared: String,
    /// What announcements begin with.
    prefix: String,
    state: Mutex<State>,
    /// Whether there is something in it that has not been written down.
    is_new: AtomicBool,
    /// Held while the list is written, so that an older one never comes last.
    writing: Mutex<()>,
    /// Told when there is something new for the list.
    changed: Notify,
}

impl OwnSignIns {
    /// Those in the folder `data_dir`. All others sign in as `shared`, and introduce
    /// themselves on topics that begin with `prefix`.
    ///
    /// # Errors
    /// The list is there and cannot be used. It has not been changed.
    pub fn load(data_dir: &Path, shared: &str, prefix: &str) -> io::Result<Self> {
        let path = data_dir.join(FILE_NAME);
        let unusable = |why: &str| {
            io::Error::other(format!(
                "the sign-ins of single devices in `{}` cannot be used ({why}) — put a saved copy \
                 back, or delete the file: each of these devices then needs a new one, which \
                 `cave-home device-sign-in add` makes",
                path.display()
            ))
        };
        let devices = match read(&path) {
            Ok(content) if is_newer(&content) => {
                return Err(io::Error::other(format!(
                    "the sign-ins of single devices in `{}` were saved by a newer version of \
                     cave-home — start that version, or put a copy from before it back",
                    path.display()
                )));
            }
            Ok(content) => understood(&content).ok_or_else(|| unusable("it is damaged"))?,
            Err(error) if error.kind() == ErrorKind::NotFound => Devices::new(),
            Err(error) => return Err(unusable(&error.to_string())),
        };
        Ok(Self {
            path,
            shared: shared.to_owned(),
            prefix: prefix.to_owned(),
            state: Mutex::new(State {
                devices,
                ..State::default()
            }),
            is_new: AtomicBool::new(false),
            writing: Mutex::default(),
            changed: Notify::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `work` finds in the state, which nobody else has meanwhile.
    fn with<T>(&self, work: impl FnOnce(&State) -> T) -> T {
        work(&self.state())
    }

    /// Make one up for the device `name`, and return its password.
    ///
    /// # Errors
    /// It cannot be called so, has one already, or the list cannot be written.
    pub fn add(&self, name: &str) -> Result<String, String> {
        self.check(name)?;
        let password = cave_home_sign_in::password(GROUPS)
            .map_err(|error| format!("This computer could not make up a password: {error}"))?;
        let own = Own {
            hash: Sha256::digest(password.as_bytes()).into(),
            is_used: false,
            tasmota: None,
            begins: false,
        };
        self.state().devices.insert(name.to_owned(), own);
        self.save().map_err(|error| {
            self.state().devices.remove(name);
            self.not_written(&error)
        })?;
        Ok(password)
    }

    fn check(&self, name: &str) -> Result<(), String> {
        let is_sign = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        if name.is_empty() || name.len() > LONGEST_NAME || !name.bytes().all(is_sign) {
            return Err(format!(
                "A device cannot be called `{name}` here: it needs 1 to {LONGEST_NAME} letters \
                 without accents, digits, `-` and `_`."
            ));
        }
        let is = |other: &str| other.eq_ignore_ascii_case(name);
        let first = self.prefix.split('/').next().unwrap_or_default();
        let mut taken = TAKEN.into_iter().chain(IN_FRONT);
        if is(&self.shared) || is(first) || taken.any(is) {
            return Err(format!(
                "`{name}` stands for something else already: choose another name."
            ));
        }
        let state = self.state();
        if state.devices.keys().any(|known| is(known)) {
            return Err(format!(
                "`{name}` has a sign-in already. For a new one take the old one away first, with \
                 `cave-home device-sign-in remove {name}`."
            ));
        }
        if state.devices.len() >= MOST {
            return Err(format!("There are {MOST} already, and no room for more."));
        }
        drop(state);
        Ok(())
    }

    /// Take the one of `name` away.
    ///
    /// # Errors
    /// It has none, or the list cannot be written.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        let removed = self.state().devices.remove(name);
        let own = removed.ok_or_else(|| {
            format!(
                "There is no sign-in for `{name}`. `cave-home device-sign-in` shows those that \
                 there are."
            )
        })?;
        self.save().map_err(|error| {
            self.state().devices.insert(name.to_owned(), own);
            self.not_written(&error)
        })
    }

    pub fn list(&self) -> Vec<Listed> {
        self.with(|state| {
            let devices = state.devices.iter().map(|(name, own)| Listed {
                name: name.clone(),
                is_used: own.is_used,
            });
            devices.collect()
        })
    }

    fn not_written(&self, error: &io::Error) -> String {
        format!("`{}` cannot be written: {error}", self.path.display())
    }

    /// Write the list down whenever a device has used its own for the first time. This
    /// does not end.
    pub async fn keep(&self) {
        loop {
            self.changed.notified().await;
            self.keep_what_is_new();
        }
    }

    /// There is something new.
    fn has_changed(&self) {
        self.is_new.store(true, Ordering::Release);
        self.changed.notify_one();
    }

    /// Write the list down if there is something new in it.
    pub fn keep_what_is_new(&self) {
        if !self.is_new.swap(false, Ordering::AcqRel) {
            return;
        }
        if let Err(error) = self.save() {
            log_line(&format!(
                "{} — after the next start the sign-in that all devices share is good for more \
                 than it is now",
                self.not_written(&error)
            ));
        }
    }

    fn save(&self) -> io::Result<()> {
        let writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let devices = self.state().devices.clone();
        let entries = devices.iter().map(|(name, own)| {
            let entry = json!({
                "password_sha256": hex(&own.hash),
                "is_used": own.is_used,
                "tasmota": own.tasmota,
            });
            (name.clone(), entry)
        });
        let entries: Map<String, Value> = entries.collect();
        let content = json!({ "version": VERSION, "devices": entries });
        let content = serde_json::to_vec_pretty(&content)?;
        let folder = self.path.parent().unwrap_or_else(|| Path::new("."));
        let unfinished = folder.join(format!(".{FILE_NAME}.unfinished"));
        match fs::remove_file(&unfinished) {
            // What an interrupted write has left there.
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = cave_home_files::create(&unfinished)?;
        file.write_all(&content)?;
        file.sync_all()?;
        fs::rename(&unfinished, &self.path)?;
        let kept = File::open(folder)?.sync_all();
        drop(writing);
        kept
    }

    /// The device whose topic `topic` is, once it has used its own sign-in.
    pub fn owner(&self, topic: &str) -> Option<String> {
        self.with(|state| {
            let owner = state.owner(topic, &self.prefix);
            let owner = owner.filter(|(_, own)| own.is_used);
            owner.map(|(name, _)| name.to_owned())
        })
    }

    /// Whether the Tasmota that is called `called` in its topics can be the one with the
    /// hardware address `address`, by which the home knows it. One with a sign-in of its
    /// own keeps its address, nobody else has that, and it does not take the one of a
    /// device that `is_elsewhere` at this moment.
    pub fn can_have(&self, called: &str, address: &str, is_elsewhere: bool) -> bool {
        let mut state = self.state();
        let mut devices = state.devices.iter();
        if let Some((owner, _)) = devices.find(|(_, own)| own.has(address)) {
            return owner == called;
        }
        let own = state.devices.get_mut(called).filter(|own| own.is_used);
        let Some(own) = own else {
            state.has_seen(address, called);
            return true;
        };
        if own.tasmota.is_some() || is_elsewhere {
            return false;
        }
        own.tasmota = Some(address.to_owned());
        drop(state);
        self.has_changed();
        true
    }

    /// Whether a device can say `payload` on the topic of a Tasmota with the hardware
    /// address `address`. `name` is that of a device with a sign-in of its own.
    fn is_that_tasmota(&self, name: Option<&str>, address: &str, payload: &[u8]) -> bool {
        // What it is called stands under `t`.
        let says: Option<Value> = serde_json::from_slice(payload).ok();
        let called = says.as_ref().and_then(|says| says.get("t")?.as_str());
        let address = &*address.to_ascii_uppercase();
        let mut state = self.state();
        let owner = state.devices.iter();
        let mut owner = owner.filter(|(_, own)| own.has(address));
        let owner = owner.next().map(|(name, own)| (name.clone(), own.is_used));
        let Some(name) = name else {
            let is_used = |called| {
                state
                    .devices
                    .get(called)
                    .is_some_and(|own: &Own| own.is_used)
            };
            if owner.is_some_and(|(_, is_used)| is_used) || called.is_some_and(is_used) {
                return false;
            }
            if let Some(called) = called {
                state.has_seen(address, called);
            }
            return true;
        };
        if let Some((owner, _)) = owner {
            return owner == name && called.is_none_or(|called| called == name);
        }
        // Another one with this address, which has none of its own, is not pushed aside.
        let is_somebody = state.seen.get(address).is_some_and(|seen| seen != name);
        if called != Some(name) || is_somebody {
            return false;
        }
        let own = state.devices.get_mut(name);
        let Some(own) = own.filter(|own| own.tasmota.is_none()) else {
            return false;
        };
        own.tasmota = Some(address.to_owned());
        drop(state);
        self.has_changed();
        true
    }
}

impl State {
    /// Remember what a Tasmota with the shared sign-in is called.
    fn has_seen(&mut self, address: &str, called: &str) {
        if self.seen.len() < MOST_SEEN || self.seen.contains_key(address) {
            self.seen.insert(address.to_owned(), called.to_owned());
        }
    }

    /// Whose topic `topic` is, which can be a filter: only what stands there in full
    /// counts.
    fn owner(&self, topic: &str, prefix: &str) -> Option<(&str, &Own)> {
        let known = |name: &str| self.devices.get_key_value(name);
        let known = |name: &str| known(name).map(|(name, own)| (&**name, own));
        let mut levels = topic.split('/');
        let first = levels.next()?;
        if let Some(own) = known(first) {
            return Some(own);
        }
        if IN_FRONT.contains(&first) {
            let name = levels.next()?;
            let own = known(name);
            if own.is_some() || first != "nuki" {
                return own;
            }
            // The home reads a number there: `3a4b5c6d` is the lock `3A4B5C6D`.
            let number = |name: &str| u32::from_str_radix(name, 16).ok();
            let lock = number(name)?;
            let mut devices = self.devices.iter();
            let own = devices.find(|(name, _)| number(name) == Some(lock));
            return own.map(|(name, own)| (&**name, own));
        }
        if let Some(address) = topic.strip_prefix(TASMOTA) {
            let address = address.split('/').next()?;
            let mut devices = self.devices.iter();
            let own = devices.find(|(_, own)| own.has(address));
            return own.map(|(name, own)| (&**name, own));
        }
        let announced = topic.strip_prefix(prefix)?.strip_prefix('/')?;
        known(announced.split('/').nth(1)?)
    }
}

/// The hardware address in the topic of a Tasmota.
fn tasmota_in(topic: &str) -> Option<&str> {
    let (address, what) = topic.strip_prefix(TASMOTA)?.split_once('/')?;
    let is_one = address.len() == 12 && address.bytes().all(|byte| byte.is_ascii_hexdigit());
    (is_one && matches!(what, "config" | "sensors")).then_some(address)
}

fn is_for_the_home(topic: &str) -> bool {
    let mut levels = topic.split('/');
    let (first, last) = (levels.next(), levels.nth(1));
    first == Some("nuki")
        && levels.next().is_none()
        && last.is_some_and(|last| FOR_THE_HOME.contains(&last))
}

impl Rights for OwnSignIns {
    fn signs_in(&self, username: &str, password: &[u8]) -> Option<bool> {
        if username == self.shared {
            return None;
        }
        let mut state = self.state();
        let own = state.devices.get_mut(username)?;
        let hash: [u8; 32] = Sha256::digest(password).into();
        let is_right = hash.ct_eq(&own.hash).into();
        let is_first = is_right && !own.is_used;
        own.is_used |= is_right;
        own.begins |= is_first;
        drop(state);
        if is_first {
            self.has_changed();
        }
        Some(is_right)
    }

    fn may_say(&self, username: Option<&str>, topic: &str, payload: &[u8]) -> Option<bool> {
        if is_for_the_home(topic) {
            return Some(false);
        }
        let own = username.filter(|name| *name != self.shared);
        if own.is_some_and(|name| !self.state().devices.contains_key(name)) {
            // Its sign-in has been taken away.
            return Some(false);
        }
        if let Some(address) = tasmota_in(topic) {
            let is_short = payload.len() <= LONGEST_ABOUT;
            return Some(is_short && self.is_that_tasmota(own, address, payload));
        }
        self.with(|state| {
            let owner = state.owner(topic, &self.prefix);
            match (own, owner) {
                (Some(own), owner) => Some(owner.is_some_and(|(name, _)| name == own)),
                (None, Some((_, owner))) if owner.is_used => Some(false),
                (None, _) => None,
            }
        })
    }

    fn may_hear(&self, username: Option<&str>, topic: &str) -> Option<bool> {
        let own = username.filter(|name| *name != self.shared)?;
        let is_own = self.with(|state| {
            let owner = state.owner(topic, &self.prefix);
            owner.is_some_and(|(name, _)| name == own)
        });
        // Many devices say everything about themselves when the home says that it is
        // there.
        let status = topic.strip_suffix("/status");
        Some(is_own || status == Some(&self.prefix) || status == Some("homeassistant"))
    }

    fn is_alone(&self, username: &str) -> bool {
        username != self.shared && self.state().devices.contains_key(username)
    }

    fn begins(&self, username: &str) -> bool {
        let begins = |own: &mut Own| std::mem::take(&mut own.begins);
        self.state().devices.get_mut(username).is_some_and(begins)
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    // Looked at before it is opened: a named pipe might wait for ever.
    let about = fs::metadata(path)?;
    if !about.is_file() || about.len() > LARGEST_FILE {
        return Ok(Vec::new());
    }
    let mut content = Vec::new();
    File::open(path)?
        .take(LARGEST_FILE)
        .read_to_end(&mut content)?;
    Ok(content)
}

/// Whether a program that knows more has written this list.
fn is_newer(content: &[u8]) -> bool {
    let list: Option<Value> = serde_json::from_slice(content).ok();
    let version = list.and_then(|list| list.get("version")?.as_u64());
    version.is_some_and(|version| version > VERSION)
}

/// The devices in the content of a list, `None` if it is not one of this program.
fn understood(content: &[u8]) -> Option<Devices> {
    let list: Value = serde_json::from_slice(content).ok()?;
    if list.get("version")?.as_u64()? != VERSION {
        return None;
    }
    let devices = list.get("devices")?.as_object()?.iter();
    let devices = devices.map(|(name, entry)| {
        let text = entry.get("password_sha256")?.as_str()?;
        let mut hash = [0; 32];
        if text.len() != 2 * hash.len() || !text.is_ascii() {
            return None;
        }
        for (place, byte) in hash.iter_mut().enumerate() {
            *byte = u8::from_str_radix(text.get(2 * place..2 * place + 2)?, 16).ok()?;
        }
        let own = Own {
            hash,
            is_used: entry.get("is_used")?.as_bool()?,
            tasmota: entry
                .get("tasmota")
                .and_then(Value::as_str)
                .map(str::to_owned),
            begins: false,
        };
        Some((name.clone(), own))
    });
    devices.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> io::Result<Self> {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let name = format!("cave-home-own-sign-ins-{}-{number}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path)?;
            Ok(Self(path))
        }

        fn load(&self) -> io::Result<OwnSignIns> {
            OwnSignIns::load(&self.0, "home", "house/new")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const SHARED: Option<&str> = Some("home");
    const GARAGE: Option<&str> = Some("garage");
    const PORCH: Option<&str> = Some("porch");

    /// A home whose garage and porch have used their own.
    fn two(folder: &Folder) -> Result<OwnSignIns, Box<dyn std::error::Error>> {
        let own = folder.load()?;
        for name in ["garage", "porch"] {
            let password = own.add(name)?;
            assert_eq!(own.signs_in(name, password.as_bytes()), Some(true));
        }
        Ok(own)
    }

    #[test]
    fn it_is_good_after_a_restart_and_its_password_is_in_no_file() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new()?;
        let own = folder.load()?;
        assert!(!folder.0.join(FILE_NAME).exists());
        let password = own.add("garage")?;
        assert_eq!(password.split('-').count(), GROUPS);
        assert!(!own.list()[0].is_used);
        for wrong in ["", "garage", &password.replace('-', "")] {
            assert_eq!(own.signs_in("garage", wrong.as_bytes()), Some(false));
        }
        assert!(!own.list()[0].is_used, "a wrong one does not count");
        assert_eq!(own.signs_in("garage", password.as_bytes()), Some(true));
        own.keep_what_is_new();
        let path = folder.0.join(FILE_NAME);
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        let text = fs::read_to_string(&path)?;
        assert!(!text.contains(&password));
        let again = folder.load()?;
        assert_eq!(again.list(), own.list());
        assert!(again.list()[0].is_used);
        assert_eq!(again.signs_in("garage", password.as_bytes()), Some(true));
        // The one that all share, and nobody, are none of its business.
        assert_eq!(again.signs_in("home", b"x"), None);
        assert_eq!(again.signs_in("attic", b"x"), None);
        again.remove("garage")?;
        assert_eq!(folder.load()?.list(), []);
        assert!(again.remove("garage").is_err());
        Ok(())
    }

    #[test]
    fn a_damaged_list_is_told_and_left_as_it_is() -> TestResult {
        let folder = Folder::new()?;
        let own = folder.load()?;
        own.add("garage")?;
        let path = folder.0.join(FILE_NAME);
        let good = fs::read_to_string(&path)?;
        for bad in [
            "",
            "{}",
            &good[..40],
            &good.replace(": 1", ": 2"),
            &good.replace("sha256\": \"", "sha256\": \"é"),
        ] {
            fs::write(&path, bad)?;
            let error = folder.load().err().ok_or("it was taken")?.to_string();
            assert!(error.contains(FILE_NAME), "{error}");
            // Nobody deletes one that is good for a newer home.
            let is_newer = bad.contains(": 2");
            assert_eq!(error.contains("by a newer version"), is_newer, "{error}");
            assert_eq!(error.contains("delete the file"), !is_newer, "{error}");
            assert_eq!(fs::read_to_string(&path)?, *bad);
        }
        Ok(())
    }

    #[test]
    fn a_name_is_one_that_a_topic_can_have() -> TestResult {
        let folder = Folder::new()?;
        let own = folder.load()?;
        own.add("Garage_1-b")?;
        for name in [
            "",
            "a/b",
            "+",
            "#",
            "a b",
            "tür",
            "home",
            "HOME",
            "house",
            "cmnd",
            "nuki",
            "tasmota",
            "tasmotas",
            "homeassistant",
            "garage_1-B",
            &"a".repeat(33),
        ] {
            assert!(own.add(name).is_err(), "{name}");
        }
        assert_eq!(own.list().len(), 1);
        let shared = OwnSignIns::load(&folder.0, "everybody", "x")?;
        assert!(shared.add("Everybody").is_err());
        Ok(())
    }

    /// What a command says has happened is in the list, and nothing else.
    #[test]
    fn what_cannot_be_written_has_not_happened() -> TestResult {
        let folder = Folder::new()?;
        let own = two(&folder)?;
        let path = folder.0.join(FILE_NAME);
        fs::remove_file(&path)?;
        fs::create_dir(&path)?;
        assert!(own.add("attic").is_err() && own.remove("porch").is_err());
        let names: Vec<_> = own.list().into_iter().map(|one| one.name).collect();
        assert_eq!(names, ["garage", "porch"]);
        Ok(())
    }

    #[test]
    fn a_device_says_and_hears_what_is_its_own() -> TestResult {
        let folder = Folder::new()?;
        let own = two(&folder)?;
        let of_the_garage = [
            "garage",
            "garage/state",
            "cmnd/garage/POWER",
            "stat/garage/RESULT",
            "tele/garage/LWT",
            "home/garage/x",
            "house/new/cover/garage/config",
            "house/new/cover/garage/door/config",
        ];
        for topic in of_the_garage {
            assert_eq!(own.may_say(GARAGE, topic, b"1"), Some(true), "{topic}");
            assert_eq!(own.may_hear(GARAGE, topic), Some(true), "{topic}");
            for other in [PORCH, SHARED, None] {
                assert_eq!(own.may_say(other, topic, b"1"), Some(false), "{topic}");
            }
            assert_eq!(own.may_hear(PORCH, topic), Some(false), "{topic}");
            // Those who share one hear what they have heard before.
            assert_eq!(own.may_hear(SHARED, topic), None, "{topic}");
            assert_eq!(own.owner(topic).as_deref(), GARAGE, "{topic}");
        }
        let of_nobody = [
            "attic/state",
            "Garage/state",
            "stat/attic/garage",
            "zigbee2mqtt/garage",
            "house/new/garage/x/config",
            "homeassistant/cover/garage/config",
            "tasmota/discovery/garage/config",
            "stat",
            "",
        ];
        for topic in of_nobody {
            assert_eq!(own.may_say(GARAGE, topic, b"1"), Some(false), "{topic}");
            assert_eq!(own.may_hear(GARAGE, topic), Some(false), "{topic}");
            assert_eq!(own.may_say(SHARED, topic, b"1"), None, "{topic}");
            assert_eq!(own.owner(topic), None, "{topic}");
        }
        // What it subscribes to is as narrow.
        for (filter, expected) in [
            ("garage/#", true),
            ("cmnd/garage/#", true),
            ("#", false),
            ("+/garage/#", false),
            ("cmnd/+/POWER", false),
            ("cmnd/tasmotas/#", false),
            ("house/new/status", true),
            ("homeassistant/status", true),
            ("house/new/#", false),
        ] {
            assert_eq!(own.may_hear(GARAGE, filter), Some(expected), "{filter}");
        }
        assert_eq!(
            own.may_say(GARAGE, "homeassistant/status", b"offline"),
            Some(false)
        );
        // Once it is taken away nothing is left of it.
        own.remove("garage")?;
        assert_eq!(own.may_say(GARAGE, "garage/state", b"1"), Some(false));
        assert_eq!(own.may_hear(GARAGE, "garage/state"), Some(false));
        let tasmota = "tasmota/discovery/00005E005309/config";
        let says = br#"{"t":"garage"}"#;
        assert_eq!(own.may_say(GARAGE, tasmota, says), Some(false));
        assert_eq!(own.may_say(SHARED, "garage/state", b"1"), None);
        Ok(())
    }

    /// The person has the new password, and the device has the old one still.
    #[test]
    fn until_a_device_uses_its_own_the_shared_one_is_as_good() -> TestResult {
        let folder = Folder::new()?;
        let own = folder.load()?;
        let password = own.add("garage")?;
        assert_eq!(own.may_say(SHARED, "garage/state", b"1"), None);
        assert_eq!(own.owner("garage/state"), None);
        own.signs_in("garage", password.as_bytes());
        assert_eq!(own.may_say(SHARED, "garage/state", b"1"), Some(false));
        Ok(())
    }

    #[test]
    fn a_tasmota_keeps_its_hardware_address() -> TestResult {
        let folder = Folder::new()?;
        let own = two(&folder)?;
        let topic = |address: &str, what| format!("tasmota/discovery/{address}/{what}");
        let (one, two, lamp) = ("00005E005301", "00005E005302", "00005E005303");
        let called = |name: &str| format!(r#"{{"t":"{name}"}}"#).into_bytes();
        let say = |who, address: &str, what, payload: &[u8]| {
            own.may_say(who, &topic(address, what), payload) == Some(true)
        };
        // A lamp with the shared sign-in has been there.
        assert!(say(SHARED, lamp, "config", &called("lamp")));
        for lamp in [lamp, &lamp.to_lowercase()] {
            assert!(!say(GARAGE, lamp, "config", &called("garage")), "{lamp}");
        }
        // Before it has said what it is, it says nothing else.
        assert!(!say(GARAGE, one, "sensors", b"{}"));
        assert!(!say(GARAGE, one, "config", &called("porch")));
        assert!(say(GARAGE, one, "config", &called("garage")));
        assert!(say(GARAGE, one, "sensors", b"{}"));
        assert!(say(GARAGE, one, "config", b""));
        assert!(!say(GARAGE, two, "config", &called("garage")), "it has one");
        assert!(
            !say(GARAGE, one, "config", &called("porch")),
            "not its name"
        );
        for who in [SHARED, PORCH] {
            for name in ["garage", "porch", "lamp"] {
                assert!(!say(who, one, "config", &called(name)), "{who:?} {name}");
                let small = one.to_lowercase();
                assert!(!say(who, &small, "config", &called(name)), "{who:?} {name}");
            }
            assert!(!say(who, one, "config", b""), "{who:?}");
        }
        // A second address that is called as the garage would have its buttons.
        assert!(!say(SHARED, two, "config", &called("garage")));
        assert!(say(SHARED, two, "config", &called("attic")));
        own.keep_what_is_new();
        let again = folder.load()?;
        assert_eq!(again.owner(&topic(one, "config")).as_deref(), GARAGE);
        // Each name is kept, so a message is not of any length.
        for (length, is_taken) in [(8 * 1024, true), (17 * 1024, false)] {
            let long = called(&"x".repeat(length));
            assert_eq!(say(SHARED, two, "config", &long), is_taken, "{length}");
        }
        for number in 0..=MOST_SEEN {
            assert!(say(
                SHARED,
                &format!("{number:012X}"),
                "config",
                &called("x")
            ));
        }
        assert_eq!(own.with(|state| state.seen.len()), MOST_SEEN);
        // Nothing else has such a topic.
        for topic in ["00005E0053/config", "00005E005304/other"] {
            let topic = format!("tasmota/discovery/{topic}");
            assert_eq!(
                own.may_say(SHARED, &topic, &called("garage")),
                None,
                "{topic}"
            );
        }
        Ok(())
    }

    /// It is the address by which the home knows it, and it says that itself.
    #[test]
    fn nobody_else_has_the_hardware_address_of_a_tasmota() -> TestResult {
        let folder = Folder::new()?;
        let own = two(&folder)?;
        own.add("attic")?;
        let (one, other) = ("00005E005301", "00005E005302");
        // Whoever shares a sign-in can be any other one that does.
        assert!(own.can_have("lamp", other, false) && own.can_have("lamp", other, true));
        assert!(!own.can_have("porch", other, true), "it is at the lamp");
        let about = format!("tasmota/discovery/{other}/config");
        assert_eq!(own.may_say(PORCH, &about, br#"{"t":"porch"}"#), Some(false));
        assert!(own.can_have("garage", one, false));
        own.keep_what_is_new();
        for own in [own, folder.load()?] {
            for name in ["lamp", "porch", "attic"] {
                assert!(!own.can_have(name, one, false), "{name}");
            }
            assert!(own.can_have("garage", &one.to_lowercase(), true));
            assert!(!own.can_have("garage", other, false), "it has one");
            // One that has not used its own yet is one of those who share.
            assert!(own.can_have("attic", other, false) && own.can_have("lamp", other, false));
            own.remove("garage")?;
            assert!(own.can_have("lamp", one, false));
        }
        Ok(())
    }

    /// As many as there can be, with the longest names, are a list that is read again.
    #[test]
    fn there_is_room_for_so_many_and_no_more() -> TestResult {
        let folder = Folder::new()?;
        let entry = json!({
            "password_sha256": "0".repeat(64), "is_used": false, "tasmota": "00005E005301",
        });
        let name = |number| format!("{number:0>LONGEST_NAME$}");
        let entries = (0..MOST).map(|number| (name(number), entry.clone()));
        let devices: Map<String, Value> = entries.collect();
        let list = json!({ "version": VERSION, "devices": devices }).to_string();
        fs::write(folder.0.join(FILE_NAME), list)?;
        // The home was stopped in the middle of writing.
        let unfinished = format!(".{FILE_NAME}.unfinished");
        fs::write(folder.0.join(unfinished), "{")?;
        let own = folder.load()?;
        let refused = own.add("garage").err().ok_or("there was room")?;
        assert!(refused.contains("512"), "{refused}");
        own.remove(&name(7))?;
        own.add("garage")?;
        assert_eq!(folder.load()?.list().len(), MOST);
        Ok(())
    }

    #[test]
    fn who_has_a_sign_in_of_its_own_is_alone() -> TestResult {
        let folder = Folder::new()?;
        let own = two(&folder)?;
        own.remove("porch")?;
        let is_alone = ["garage", "porch", "home", "attic"].map(|name| own.is_alone(name));
        assert_eq!(is_alone, [true, false, false, false]);
        // What others have left for it goes when it comes for the first time.
        let begins = ["garage", "garage", "porch", "home"].map(|name| own.begins(name));
        assert_eq!(begins, [true, false, false, false]);
        let password = own.add("porch")?;
        for (password, begins) in [("wrong", false), (&*password, true), (&*password, false)] {
            own.signs_in("porch", password.as_bytes());
            assert_eq!(own.begins("porch"), begins);
        }
        Ok(())
    }

    #[test]
    fn a_lock_is_told_by_the_home_alone() -> TestResult {
        let folder = Folder::new()?;
        let own = folder.load()?;
        let password = own.add("3A4B5C6D")?;
        own.signs_in("3A4B5C6D", password.as_bytes());
        for who in [SHARED, Some("3A4B5C6D"), None] {
            for what in ["lockAction", "lock", "unlock"] {
                let topic = format!("nuki/3A4B5C6D/{what}");
                assert_eq!(own.may_say(who, &topic, b"1"), Some(false), "{who:?}");
            }
        }
        // For the home all of these are one number.
        for number in ["3A4B5C6D", "3a4b5c6d", "003A4b5c6D"] {
            let state = format!("nuki/{number}/state");
            assert_eq!(own.may_say(Some("3A4B5C6D"), &state, b"1"), Some(true));
            for who in [SHARED, None] {
                assert_eq!(own.may_say(who, &state, b"1"), Some(false), "{state}");
            }
        }
        for other in ["nuki/1", "nuki/3A4B5C6E", "nuki/attic", "stat/3a4b5c6d"] {
            let state = format!("{other}/state");
            assert_eq!(own.may_say(SHARED, &state, b"1"), None, "{state}");
        }
        Ok(())
    }
}
