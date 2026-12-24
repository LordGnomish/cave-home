// SPDX-License-Identifier: Apache-2.0
//! `ecowitt:`: a weather station of Ecowitt, or several. The station sends what it
//! measures to an address that somebody types into it once. The home makes that up at
//! the first start with this section, and keeps it in [`FILE_NAME`]. Without the section
//! there is no such address ([`cave_home_portal_server::Deliveries`]).
//!
//! What a person writes stands in `docs/devices/weather-station.md`. Home Assistant has a
//! dialogue for it and no section.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Expected, Value};
use cave_home_garden::Lang;
use cave_home_garden::ecowitt::{Heard, Listener, MOST_STATIONS, Stations, StationsConfig};
use cave_home_portal_server::{Delivered, Delivery};
use std::fmt::Write as _;
use std::fs;
use std::future::{Future, ready};
use std::io::{self, ErrorKind, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The file with the address, for a person.
const FILE_NAME: &str = "weather-station.txt";

/// What stands in front of it there.
const FIELD: &str = "Path:";

/// And in front of the word that nobody can guess.
const PATH: &str = "/api/webhook/";

pub struct WeatherStations;

pub struct Running {
    /// Ends first: nothing arrives any more.
    delivery: Delivery,
    stations: Stations,
}

impl Adapter for WeatherStations {
    const NAME: &'static str = "your weather station";
    type Settings = StationsConfig;
    type Running = Running;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<StationsConfig> {
        let settings = reading.section("ecowitt", settings)?;
        Some(StationsConfig {
            language: language(home),
            ..settings
        })
    }

    fn start(
        settings: &StationsConfig,
        with: &With,
    ) -> impl Future<Output = Result<Running, NotNow>> + Send {
        ready(listen(settings, with))
    }

    async fn stop(running: Running) {
        drop(running.delivery);
        running.stations.stop().await;
    }
}

fn listen(settings: &StationsConfig, with: &With) -> Result<Running, NotNow> {
    let path = with.folder.join(FILE_NAME);
    let shown = path.display();
    let word = word_in(&path).map_err(|error| match error {
        Unusable::NoPath => NotNow::Never(format!(
            "there is no `{FIELD}` with an address in {shown}. If you delete the file, the next \
             start makes a new address, and your station needs it"
        )),
        Unusable::File(reason) => NotNow::Later(Some(format!("{shown} cannot be used: {reason}"))),
    })?;
    let stations = Stations::start(settings.clone(), &with.home);
    let teller = Teller {
        listener: stations.listener(),
        is_wrong: AtomicBool::new(false),
        is_full: AtomicBool::new(false),
        is_there: AtomicBool::new(false),
    };
    let delivery = with
        .deliveries
        .open(&word, move |delivered| teller.hear(delivered))
        .ok_or_else(|| {
            let what = format!(
                "the address in {shown} is none: it needs 32 or more small letters and digits \
                 behind `{PATH}`"
            );
            NotNow::Never(what)
        })?;
    log_line(&format!(
        "your home listens to your weather station; what to type into the station is in {shown}"
    ));
    Ok(Running { delivery, stations })
}

/// Says once what a household has to know about what arrives.
struct Teller {
    listener: Listener,
    /// Told that something else came.
    is_wrong: AtomicBool,
    /// Told that there is no place for one more.
    is_full: AtomicBool,
    /// Told that a station is there.
    is_there: AtomicBool,
}

impl Teller {
    fn hear(&self, delivered: Delivered<'_>) -> bool {
        let heard = match delivered {
            Delivered::Form(fields) => self.listener.hear(fields),
            Delivered::Other => Heard::NoStation,
        };
        let is_first = |told: &AtomicBool| !told.swap(true, Ordering::Relaxed);
        match heard {
            Heard::Taken if is_first(&self.is_there) => {
                log_line("your weather station has said something for the first time");
            }
            Heard::NoStation if is_first(&self.is_wrong) => log_line(
                "something that is no message of an Ecowitt station has come to the address of \
                 your weather station: choose the protocol `Ecowitt` in its settings",
            ),
            Heard::TooMany if is_first(&self.is_full) => log_line(&format!(
                "one more weather station has sent something, and your home has {MOST_STATIONS} \
                 already; it is heard as soon as one of them has said nothing for three days"
            )),
            _ => {}
        }
        heard == Heard::Taken
    }
}

/// Why there is no address.
enum Unusable {
    File(io::Error),
    NoPath,
}

/// The word in the file at `path`, which is made if it is not there.
fn word_in(path: &Path) -> Result<String, Unusable> {
    let text = match fs::read_to_string(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let word = new_word().map_err(Unusable::File)?;
            write(path, &word).map_err(Unusable::File)?;
            return Ok(word);
        }
        text => text.map_err(Unusable::File)?,
    };
    let mut lines = text.lines().map(str::trim);
    let written = lines.find_map(|line| line.strip_prefix(FIELD));
    let word = written.and_then(|written| written.trim().strip_prefix(PATH));
    word.map(str::to_owned).ok_or(Unusable::NoPath)
}

/// 128 random bits in hexadecimal. Home Assistant takes 256; nobody guesses these either.
fn new_word() -> io::Result<String> {
    let bytes = cave_home_sign_in::random::<16>()?;
    let mut word = String::new();
    for byte in bytes {
        // A text takes everything.
        let _ = write!(word, "{byte:02x}");
    }
    Ok(word)
}

fn write(path: &Path, word: &str) -> io::Result<()> {
    let text = format!(
        "\
What to type into your weather station of Ecowitt, so that it sends what it
measures to your home.

In the app of the station, or on its page in your network, open the weather
services and there `Customized`. Switch it on, and choose:

Protocol: Ecowitt
Server: the address of your home, the one you open its page with, without the
        port: 192.0.2.7 for example
Port: the one of that page, 8123 unless you have chosen another
{FIELD} {PATH}{word}
Interval: 60 seconds

If the app puts a / in front of the path by itself, leave out the first one.

Keep this file private: whoever knows the path can tell your home any weather.
If you delete it, the next start makes a new path, and the station needs it.
"
    );
    // Complete or not there at all.
    let new = path.with_extension("new");
    match fs::remove_file(&new) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = cave_home_files::create(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&new, path)
}

fn language(home: &HomeSettings) -> Lang {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "de" => Lang::De,
        "tr" => Lang::Tr,
        _ => Lang::En,
    }
}

/// The section alone is enough. In it is what the household calls its station.
fn settings(section: &Section<'_>) -> Option<StationsConfig> {
    let node = section.one()?;
    if matches!(node.value, Value::Nothing) {
        return Some(StationsConfig::default());
    }
    let block = node.block("your weather station", section.found)?;
    let name = block.take("name", |node| {
        let name = node.to_text()?.trim();
        (!name.is_empty())
            .then(|| name.to_owned())
            .ok_or(Expected::Text)
    });
    block.finish();
    Some(StationsConfig {
        name,
        ..StationsConfig::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_section_alone_is_enough() -> TestResult {
        let german = HomeSettings {
            language: Some("de-AT".to_owned()),
            ..HomeSettings::default()
        };
        for (text, expected) in [
            ("", None),
            ("ecowitt:\n", Some(None)),
            ("ecowitt:\n  name: Garten\n", Some(Some("Garten"))),
        ] {
            let mut reading = home_with(text)?;
            let settings = WeatherStations::read(&mut reading, &german);
            let name = settings.as_ref().map(|settings| settings.name.as_deref());
            assert_eq!(name, expected, "{text}");
            assert!(settings.is_none_or(|settings| settings.language == Lang::De));
            assert_eq!(told(reading), [""; 0], "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_a_sentence() -> TestResult {
        for (text, expected) in [
            ("ecowitt:\n  name: [a]\n", "line 2: `name` needs a text"),
            ("ecowitt:\n  host: 192.0.2.40\n", "line 2: "),
        ] {
            let mut reading = home_with(text)?;
            let settings = WeatherStations::read(&mut reading, &HomeSettings::default());
            assert!(settings.is_none(), "{text}");
            let told = told(reading);
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].contains(expected), "{told:?}");
        }
        Ok(())
    }
}
