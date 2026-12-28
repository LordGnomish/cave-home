// SPDX-License-Identifier: Apache-2.0
//! What the entities can do, as each of them has said last.
//!
//! An adapter reports it together with the state ([`crate::feature`]), and it
//! holds as well while nobody knows how the device is: a heater that cannot be
//! reached for a moment is one that takes a temperature all the same. So the
//! home remembers it, and it stands in the state of an entity that cannot be
//! reached, or is back and has not reported yet. In Home Assistant it does too: the
//! `capability_attributes` of the components, the
//! `supported_features` and what the entity is (`__async_calculate_state`,
//! `helpers/entity.py`). There all of that comes from the entity as it is now,
//! and here from its last report, which counts in full whatever the state is.
//!
//! It is there after a restart, as in the registry of Home Assistant
//! (`capabilities` and `supported_features` of a `RegistryEntry`,
//! `helpers/entity_registry.py`), and in a file of its own, [`FILE_NAME`]:
//!
//! ```json
//! {
//!   "version": 1,
//!   "entities": [
//!     {
//!       "platform": "tasmota",
//!       "domain": "light",
//!       "unique_id": "00005E005301-1",
//!       "can": { "supported_color_modes": ["hs"] }
//!     }
//!   ]
//! }
//! ```
//!
//! Every device says the same again with its first report, so nothing is lost
//! with this file. One that cannot be read is as good as none, while the names
//! and rooms ([`crate::storage`]) stop the start then, and a change can wait a
//! minute before it is written. And whoever looks after the names does not have to
//! look for them between the effects of a lamp.

use crate::storage::write_whole;
use crate::{Attributes, DataFolder, services};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;

/// The name of the file in the data folder.
const FILE_NAME: &str = "what-devices-can-do.json";

/// The version of the file, and the only one that is read.
const VERSION: u64 = 1;

const FEATURES: &str = "supported_features";

/// What an entity of any domain can say about what it is and can do.
const OF_ALL: [&str; 4] = [FEATURES, "device_class", "icon", "unit_of_measurement"];

/// What an entity of `domain` can say besides. Home Assistant has all of it in
/// `capability_attributes`, but for `percentage_step`, `code_format` and
/// `code_arm_required`: there a service asks the entity itself for them, and
/// here it goes by the state. And but for `attribution`, which every entity there
/// keeps.
fn of_domain(domain: &str) -> &'static [&'static str] {
    match domain {
        "alarm_control_panel" => &["code_arm_required", "code_format"],
        "climate" => &[
            "fan_modes",
            "hvac_modes",
            "max_humidity",
            "max_temp",
            "min_humidity",
            "min_temp",
            "preset_modes",
            "swing_horizontal_modes",
            "swing_modes",
            "target_humidity_step",
            "target_temp_step",
            "temperature_unit",
        ],
        "cover" => &[
            "closed_tilt_positions",
            "open_tilt_position",
            "supported_speeds",
            "tilt_end_angle",
            "tilt_start_angle",
        ],
        "event" => &["event_types"],
        "fan" => &["percentage_step", "preset_modes"],
        "humidifier" => &[
            "available_modes",
            "max_humidity",
            "min_humidity",
            "target_humidity_step",
        ],
        "light" => &[
            "effect_list",
            "max_color_temp_kelvin",
            "min_color_temp_kelvin",
            "supported_color_modes",
        ],
        "lock" => &["code_format"],
        "media_player" => &["sound_mode_list", "source_list"],
        "number" => &["max", "min", "mode", "step"],
        "select" => &["options"],
        "sensor" => &["options", "state_class"],
        "siren" => &["available_tones"],
        "text" => &["max", "min", "mode", "pattern"],
        "vacuum" => &["fan_speed_list"],
        "water_heater" => &[
            "max_temp",
            "min_temp",
            "operation_list",
            "target_temp_step",
            "temperature_unit",
        ],
        "weather" => &[
            "attribution",
            "precipitation_unit",
            "pressure_unit",
            "temperature_unit",
            "visibility_unit",
            "wind_speed_unit",
        ],
        _ => &[],
    }
}

/// What an entity of `domain` says about what it can do, in the attributes
/// `said`.
pub fn of(domain: &str, said: &Attributes) -> Attributes {
    let own = of_domain(domain);
    let is_one = |name: &str| OF_ALL.contains(&name) || own.contains(&name);
    let abilities = said.iter().filter(|(name, _)| is_one(name));
    let mut abilities: Attributes = abilities
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    // Not in so many words: a cover that says where it is can be moved there.
    if !abilities.contains_key(FEATURES) {
        let features = services::features(domain, said);
        if features > 0 {
            abilities.insert(FEATURES.to_owned(), features.into());
        }
    }
    abilities
}

/// What is in the file, in the order of the entity ids.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    version: u64,
    entities: Vec<Able>,
}

/// An entity, by what tells it from all others, and what it can do.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Able {
    pub platform: String,
    pub domain: String,
    pub unique_id: String,
    pub can: Attributes,
}

/// The file of one home, which has the folder for itself.
#[derive(Debug)]
pub struct AbilitiesFile {
    folder: DataFolder,
    /// What the file says, `None` if nobody knows.
    says: Option<Vec<Able>>,
    /// Whether the last attempt to write it ended in an error.
    has_failed: bool,
}

impl AbilitiesFile {
    /// The file in `folder`, and what it says. What cannot be read is a line in
    /// the log.
    pub fn open(folder: DataFolder) -> Self {
        let path = folder.path().join(FILE_NAME);
        let says = match read(&path) {
            Ok(says) => Some(says),
            Err(error) if error.kind() == ErrorKind::NotFound => Some(Vec::new()),
            Err(error) => {
                tracing::warn!(
                    target: "cave_home_hub",
                    "what your devices can do cannot be read in `{}` ({error}) — nothing is \
                     lost: each of them says it again as soon as it is there",
                    path.display()
                );
                None
            }
        };
        Self {
            folder,
            says,
            has_failed: false,
        }
    }

    /// What the file says.
    pub fn says(&self) -> &[Able] {
        self.says.as_deref().unwrap_or_default()
    }

    /// Have `able` in the file. Nothing is written when it is there already.
    ///
    /// That it cannot be written is one line in the log, and it is tried again
    /// with the next change: a home does well without it.
    pub fn save(&mut self, able: Vec<Able>) {
        if self.says.as_ref() == Some(&able) {
            return;
        }
        let kept = Kept {
            version: VERSION,
            entities: able,
        };
        let content = serde_json::to_vec(&kept).map_err(io::Error::from);
        let written = content.and_then(|mut content| {
            content.push(b'\n');
            write_whole(&self.folder, FILE_NAME, &content)
        });
        match written {
            Ok(()) => {
                self.says = Some(kept.entities);
                self.has_failed = false;
            }
            Err(error) => {
                if !self.has_failed {
                    tracing::warn!(
                        target: "cave_home_hub",
                        "what your devices can do is not saved ({error}) — after a restart your \
                         home knows it as soon as each of them has said it again"
                    );
                }
                // The file may have changed all the same.
                self.says = None;
                self.has_failed = true;
            }
        }
    }
}

/// What the file at `path` says.
fn read(path: &Path) -> io::Result<Vec<Able>> {
    // Looked at before it is opened: opening something that is no file, a
    // named pipe say, might wait for ever.
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("it is no file"));
    }
    let kept: Kept = serde_json::from_slice(&fs::read(path)?)?;
    if kept.version == VERSION {
        Ok(kept.entities)
    } else {
        Err(io::Error::other("it is of another version of cave-home"))
    }
}

#[cfg(test)]
mod tests {
    use super::{AbilitiesFile, Able, FILE_NAME};
    use crate::testing::Log;
    use crate::{Attributes, DataFolder};
    use serde_json::json;
    use std::error::Error;
    use std::path::PathBuf;
    use std::{fs, io};

    fn lamp(effect: &str) -> Vec<Able> {
        vec![Able {
            platform: "test".to_owned(),
            domain: "light".to_owned(),
            unique_id: "1".to_owned(),
            can: Attributes::from([("effect_list".to_owned(), json!([effect]))]),
        }]
    }

    /// A new folder of this name.
    fn folder(name: &str) -> Result<PathBuf, io::Error> {
        let name = format!("cave-home-hub-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    /// As for the names and rooms: the new file has its name, and the disk does
    /// not say that it has kept that. The lamp is as it was before then.
    #[test]
    fn after_an_error_the_file_is_written_whatever_it_may_say() -> Result<(), Box<dyn Error>> {
        // The next test hears the same line. Whether somebody listens to a line is found
        // out once for the whole program, so somebody does here as well.
        let _listening = tracing::subscriber::set_default(Log::default());
        let path = folder("abilities")?;
        let mut file = AbilitiesFile::open(DataFolder::take(path.as_path())?);
        file.save(lamp("Candle"));
        let whole = std::mem::replace(&mut file.folder, DataFolder::that_keeps_nothing(&path)?);
        file.save(lamp("Sea"));
        assert!(fs::read_to_string(path.join(FILE_NAME))?.contains("Sea"));
        file.folder = whole;
        file.save(lamp("Candle"));
        assert!(fs::read_to_string(path.join(FILE_NAME))?.contains("Candle"));
        fs::remove_dir_all(&path)?;
        Ok(())
    }

    /// A disk that is full stays so for a while. It is said once, and again when
    /// it has been all right in between.
    #[test]
    fn that_it_cannot_be_written_is_said_once() -> Result<(), Box<dyn Error>> {
        let log = Log::default();
        let _listening = tracing::subscriber::set_default(log.clone());
        let path = folder("said-once")?;
        let mut file = AbilitiesFile::open(DataFolder::take(path.as_path())?);
        for lines in 1..=2 {
            let whole = std::mem::replace(&mut file.folder, DataFolder::that_keeps_nothing(&path)?);
            file.save(lamp("Candle"));
            file.save(lamp("Sea"));
            let said = log.said();
            let start = "what your devices can do is not saved (";
            assert!(said.iter().all(|line| line.starts_with(start)), "{said:?}");
            assert_eq!(said.len(), lines);
            file.folder = whole;
            file.save(lamp("Candle"));
        }
        fs::remove_dir_all(&path)?;
        Ok(())
    }
}
