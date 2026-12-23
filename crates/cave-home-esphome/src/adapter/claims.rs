// SPDX-License-Identifier: Apache-2.0
//! Which device belongs to which entry of the settings, and what is remembered
//! of it, also after a start of the home.
//!
//! What is remembered is in a file for its owner only: the address of the
//! network at which a device was, its MAC address, and a print of its key. The
//! key itself stands in the settings and nowhere else.

use super::key::Key;
use super::mac::MacAddress;
use super::trouble::Trouble;
use super::{DeviceConfig, TARGET};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

/// The name of the file, in the data folder of the home.
pub const FILE_NAME: &str = "esphome-devices.json";

/// How many devices are remembered. A home does not have nearly as many.
const MOST: usize = 4096;

/// What tells one key from another and does not say what the key is.
type Print = [u8; 32];

fn print(key: &Key) -> Print {
    Sha256::digest(key.bytes()).into()
}

/// A device that has been reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// The entry it is connected with at the moment.
    with: Option<usize>,
    /// The key it has been spoken to with, `None` if it had none.
    key: Option<Print>,
    /// Whether it sleeps most of the time.
    pub sleeps: bool,
}

impl Known {
    pub const fn has_key(self) -> bool {
        self.key.is_some()
    }
}

#[derive(Default)]
struct State {
    known: BTreeMap<MacAddress, Known>,
    /// The device that was reached last by each entry.
    last: Vec<Option<MacAddress>>,
}

/// Which entry a device belongs to.
///
/// A device belongs to the one that has reached it for as long as it is
/// connected. After that it can be found at the address of another one: the
/// router has swapped the two.
#[derive(Default)]
pub struct Claims {
    /// The entries, by their addresses in the network.
    places: Vec<String>,
    keys: Vec<Key>,
    /// The devices that the settings name. They belong to that entry alone.
    named: BTreeMap<MacAddress, usize>,
    state: Mutex<State>,
    /// Where it is remembered, if it is.
    file: Option<PathBuf>,
    /// Held while the file is written.
    writing: Mutex<()>,
}

impl Claims {
    /// Those of `devices`, with what is remembered in `folder`.
    pub fn of(devices: &[DeviceConfig], folder: Option<&Path>) -> Self {
        let mut named = BTreeMap::new();
        for (number, device) in devices.iter().enumerate() {
            for mac in device.mac.into_iter().chain(device.stands_in_for()) {
                named.entry(mac).or_insert(number);
            }
        }
        let place =
            |device: &DeviceConfig| format!("{} {}", device.host.to_lowercase(), device.port);
        let places: Vec<String> = devices.iter().map(place).collect();
        let file = folder.map(|folder| folder.join(FILE_NAME));
        let state = file.as_deref().map_or_else(State::default, |file| {
            read(file, &places).unwrap_or_else(|_| {
                tracing::warn!(
                    target: TARGET,
                    "what your home remembers of your ESPHome devices cannot be read, so each \
                     device that answers first is the right one"
                );
                State::default()
            })
        });
        Self {
            places,
            keys: devices.iter().filter_map(|one| one.key.clone()).collect(),
            named,
            state: Mutex::new(state),
            file,
            writing: Mutex::default(),
        }
    }

    /// The device that was reached last by the entry `number`.
    pub fn last(&self, number: usize) -> Option<MacAddress> {
        self.state.lock().last.get(number).copied().flatten()
    }

    /// Whether the settings name the device `mac` for another entry.
    pub fn is_for_another(&self, number: usize, mac: MacAddress) -> bool {
        self.named.get(&mac).is_some_and(|entry| *entry != number)
    }

    pub fn known(&self, mac: MacAddress) -> Option<Known> {
        self.state.lock().known.get(&mac).copied()
    }

    /// The key of the device `mac`, if it had one that still stands in the
    /// settings.
    pub fn key_of(&self, mac: MacAddress) -> Option<Key> {
        let wanted = self.known(mac)?.key?;
        self.keys.iter().find(|key| print(key) == wanted).cloned()
    }

    /// The entry `number` has reached the device that has these `names`, with
    /// `key`. The first name is its own.
    ///
    /// # Errors
    /// It is connected with another entry.
    pub fn claim(
        &self,
        number: usize,
        names: [MacAddress; 2],
        key: Option<&Key>,
        sleeps: bool,
    ) -> Result<(), Trouble> {
        let own = Known {
            with: Some(number),
            key: key.map(print),
            sleeps,
        };
        let mut state = self.state.lock();
        let is_with_another = |name| {
            let known: Option<&Known> = state.known.get(name);
            known.is_some_and(|known| known.with.is_some_and(|with| with != number))
        };
        if names.iter().any(is_with_another) {
            return Err(Trouble::Twice);
        }
        state.known.extend(names.map(|name| (name, own)));
        for last in &mut state.last {
            // It is here now, and not there.
            *last = last.filter(|last| *last != names[0]);
        }
        if state.last.len() <= number {
            state.last.resize(number + 1, None);
        }
        state.last[number] = Some(names[0]);
        drop(state);
        Ok(())
    }

    /// The entry `number` is not connected any more.
    pub fn let_go(&self, number: usize) {
        for known in self.state.lock().known.values_mut() {
            known.with = known.with.filter(|with| *with != number);
        }
    }

    /// Write down what there is to remember, if that is another thing than
    /// before. It takes its time.
    pub fn save(&self) {
        let Some(file) = &self.file else { return };
        let _alone = self.writing.lock();
        let text = self.to_text();
        if fs::read_to_string(file).is_ok_and(|before| before == text) {
            return;
        }
        if write(file, &text).is_err() {
            tracing::warn!(
                target: TARGET,
                "your home cannot write down which ESPHome devices it has reached; check that \
                 there is room on its disk"
            );
        }
    }

    fn to_text(&self) -> String {
        let state = self.state.lock();
        let devices: Vec<Value> = state
            .known
            .iter()
            .map(|(mac, known)| {
                let key = known.key.map(to_text);
                json!({ "mac": mac.to_string(), "key": key, "sleeps": known.sleeps })
            })
            .collect();
        let last = self.places.iter().zip(&state.last);
        let last =
            last.filter_map(|(place, mac)| Some((place.clone(), json!(mac.as_ref()?.to_string()))));
        let last: serde_json::Map<String, Value> = last.collect();
        drop(state);
        format!("{:#}\n", json!({ "devices": devices, "last": last }))
    }
}

/// What is in `file`, for the entries at `places`. A file that is not there says
/// nothing.
fn read(file: &Path, places: &[String]) -> io::Result<State> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(State::default()),
        Err(error) => return Err(error),
    };
    let content: Value = serde_json::from_str(&text)?;
    let wrong = || io::Error::from(ErrorKind::InvalidData);
    let mac = |value: &Value| {
        let mac = value.as_str().and_then(|text| text.parse().ok());
        mac.ok_or_else(wrong)
    };
    let devices = content["devices"].as_array().ok_or_else(wrong)?;
    let mut known = BTreeMap::new();
    for device in devices.iter().take(MOST) {
        let key = match &device["key"] {
            Value::Null => None,
            key => Some(key.as_str().and_then(from_text).ok_or_else(wrong)?),
        };
        let it = Known {
            with: None,
            key,
            // A file from before this was written down does not say.
            sleeps: device["sleeps"] == json!(true),
        };
        known.insert(mac(&device["mac"])?, it);
    }
    let last = content["last"].as_object().ok_or_else(wrong)?;
    let last = places
        .iter()
        .map(|place| last.get(place).map(mac).transpose());
    Ok(State {
        known,
        last: last.collect::<io::Result<_>>()?,
    })
}

/// Have `text` in `file`, or what was there before if that fails.
fn write(file: &Path, text: &str) -> io::Result<()> {
    let new = file.with_extension("new");
    match fs::remove_file(&new) {
        // From a time when there was no room, say.
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut written = cave_home_files::create(&new)?;
    written.write_all(text.as_bytes())?;
    written.sync_all()?;
    fs::rename(&new, file)
}

fn to_text(print: Print) -> String {
    STANDARD.encode(print)
}

fn from_text(text: &str) -> Option<Print> {
    STANDARD.decode(text).ok()?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::{Claims, FILE_NAME, from_text, to_text};
    use crate::adapter::trouble::Trouble;
    use crate::adapter::{DeviceConfig, Key, MacAddress};
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A folder of its own for a test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> std::io::Result<Self> {
            let name = format!("cave-home-esphome-claims-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder)?;
            Ok(Self(folder))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn device(host: &str, key: Option<[u8; 32]>) -> DeviceConfig {
        DeviceConfig {
            key: key.map(Key::from),
            ..DeviceConfig::new(host)
        }
    }

    #[test]
    fn a_print_is_written_and_read() {
        let print = std::array::from_fn(|at| u8::try_from(at * 7).unwrap_or(9));
        assert_eq!(from_text(&to_text(print)), Some(print));
        for text in ["", "AAAA", "é", &"A".repeat(43)] {
            assert_eq!(from_text(text), None, "{text}");
        }
    }

    /// The entries stand in another order after the start, and one is gone.
    #[test]
    fn what_was_reached_is_known_after_a_start() -> TestResult {
        let folder = Folder::new("start")?;
        let [a, b, c]: [MacAddress; 3] = [
            "00:00:5E:00:53:01".parse()?,
            "00:00:5E:00:53:02".parse()?,
            "00:00:5E:00:53:03".parse()?,
        ];
        let devices = [
            device("a", Some([1; 32])),
            device("b", None),
            device("c", Some([3; 32])),
        ];
        let claims = Claims::of(&devices, Some(&folder.0));
        for (number, mac) in [a, b, c].into_iter().enumerate() {
            claims
                .claim(number, [mac, mac], devices[number].key.as_ref(), mac == b)
                .map_err(|trouble| format!("{trouble:?}"))?;
        }
        assert_eq!(claims.claim(1, [a, a], None, false), Err(Trouble::Twice));
        claims.save();
        let file = folder.0.join(FILE_NAME);
        assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
        let key = to_text([1; 32]);
        assert!(!fs::read_to_string(&file)?.contains(&key));

        // The case of a name in the network does not matter.
        let (first, second) = (device("A", Some([1; 32])), device("B", None));
        let claims = Claims::of(&[second, first], Some(&folder.0));
        assert_eq!((claims.last(0), claims.last(1)), (Some(b), Some(a)));
        assert_eq!(claims.key_of(a), Some(Key::from([1; 32])));
        assert_eq!(claims.key_of(b), None);
        // Its key does not stand in the settings any more. That it had one is
        // known all the same.
        assert_eq!(claims.key_of(c), None);
        let has_key = |mac| claims.known(mac).map(super::Known::has_key);
        assert_eq!(
            [a, b, c].map(has_key),
            [Some(true), Some(false), Some(true)]
        );
        let sleeps = |mac| claims.known(mac).map(|known| known.sleeps);
        assert_eq!([a, b].map(sleeps), [Some(false), Some(true)]);
        // Nobody is connected yet.
        assert_eq!(claims.claim(0, [a, a], None, false), Ok(()));
        // Where it was before nobody waits for it.
        assert_eq!((claims.last(0), claims.last(1)), (Some(a), None));
        Ok(())
    }

    #[test]
    fn a_damaged_file_is_replaced() -> TestResult {
        let folder = Folder::new("damaged")?;
        let mac: MacAddress = "00:00:5E:00:53:01".parse()?;
        let file = folder.0.join(FILE_NAME);
        for text in [
            "",
            "{}",
            "[1]",
            r#"{"devices": [{"mac": "x"}], "last": {}}"#,
            r#"{"devices": [{"mac": "00:00:5E:00:53:01", "key": "1"}], "last": {}}"#,
            r#"{"devices": [], "last": {"a 6053": 1}}"#,
        ] {
            fs::write(&file, text)?;
            // Left over from a time when there was no room.
            fs::write(file.with_extension("new"), "half")?;
            let claims = Claims::of(&[device("a", None)], Some(&folder.0));
            assert_eq!(claims.last(0), None, "{text}");
            assert_eq!(claims.claim(0, [mac, mac], None, false), Ok(()));
            claims.save();
            let claims = Claims::of(&[device("a", None)], Some(&folder.0));
            assert_eq!(claims.last(0), Some(mac), "{text}");
        }
        Ok(())
    }
}
