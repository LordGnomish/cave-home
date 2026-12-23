// SPDX-License-Identifier: Apache-2.0
//! Devices with Matter. They need no section: a device comes with the code from
//! its box, in an order to the home that runs ([`crate::orders`]). Such orders
//! add one, show all of them and remove one.
//!
//! Nothing listens for them until there is one, or until `matter:` stands in
//! `configuration.yaml`, which has nothing in it. From the first device on there
//! is a file with the key of the home, and that is reason enough.

use super::hue::word_of;
use super::{Adapter, NotNow, With};
use crate::cli::AGREED;
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::{log_line, one_line};
use crate::orders::{Say, Taking};
use cave_home_hub::Home;
use cave_home_matter::codes::SetupCode;
use cave_home_matter::home::{
    Device, Language, Matter, MatterConfig, PLATFORM, RemoveError, Removed,
};
use cave_home_matter::store::FILE_NAME;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{RwLock, RwLockReadGuard};

/// The section, and to whom the orders go.
const NAME: &str = "matter";

/// The longest name in a line for a person.
const LONGEST_NAME: usize = 60;

pub struct MatterDevices;

/// What a home has written about it, and what else it has to know.
#[derive(Debug, PartialEq, Eq)]
pub struct Settings {
    /// Whether the section is there.
    is_wanted: bool,
    language: Language,
}

pub struct Running {
    /// Ends first: nobody adds a device any more.
    orders: Taking,
    devices: Arc<Devices>,
}

impl Adapter for MatterDevices {
    const NAME: &'static str = "Matter";
    type Settings = Settings;
    type Running = Running;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Settings> {
        Some(Settings {
            is_wanted: reading.section(NAME, nothing).is_some(),
            language: match word_of(home).as_str() {
                "de" => Language::German,
                "tr" => Language::Turkish,
                _ => Language::English,
            },
        })
    }

    async fn start(settings: &Settings, with: &With) -> Result<Running, NotNow> {
        let devices = Arc::new(Devices {
            home: with.home.clone(),
            folder: with.folder.clone(),
            language: settings.language,
            matter: RwLock::default(),
        });
        // Devices from before whose key is gone are a reason as well: somebody
        // has to be told.
        let has_been_there = with.folder.join(FILE_NAME).try_exists().unwrap_or(true)
            || !with.home.own_entities(PLATFORM).is_empty();
        if settings.is_wanted || has_been_there {
            // Somebody can put a saved copy of the file back while the home runs.
            let started = devices.started().await;
            started.map_err(|why| NotNow::Later(Some(why)))?;
        }
        let for_orders = devices.clone();
        let orders = with.orders.take_for(NAME, move |words, say| {
            let devices = for_orders.clone();
            async move { devices.follow(&words, &say).await }
        });
        Ok(Running { orders, devices })
    }

    async fn stop(running: Running) {
        drop(running.orders);
        // Whoever has given an order does not wait any more.
        let matter = running.devices.matter.write().await.take();
        if let Some(matter) = matter {
            matter.stop().await;
        }
    }
}

/// The section with nothing in it.
fn nothing(section: &Section<'_>) -> Option<()> {
    let block = section.one()?.block("Matter", section.found)?;
    block.finish();
    Some(())
}

/// The Matter devices of the home.
struct Devices {
    home: Home,
    folder: PathBuf,
    language: Language,
    /// It while it runs.
    matter: RwLock<Option<Matter>>,
}

impl Devices {
    /// Has it run. The error is for a person.
    async fn started(&self) -> Result<(), String> {
        let mut matter = self.matter.write().await;
        if matter.is_some() {
            return Ok(());
        }
        let config = MatterConfig {
            language: self.language,
            ..MatterConfig::new(&self.folder)
        };
        let started = Matter::start(config, self.home.clone()).await;
        *matter = Some(started.map_err(|error| error.to_string())?);
        drop(matter);
        log_line("your home listens to its Matter devices");
        Ok(())
    }

    /// It if it runs.
    async fn running(&self) -> Option<RwLockReadGuard<'_, Matter>> {
        RwLockReadGuard::try_map(self.matter.read().await, Option::as_ref).ok()
    }

    async fn follow(&self, words: &[String], say: &Say) -> Result<String, String> {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match *words.as_slice() {
            ["add", code] => self.add(code, say).await,
            ["devices"] => Ok(self.list().await),
            ["remove", name] => self.would_remove(name).await,
            ["remove", name, AGREED] => self.remove(name).await,
            _ => Err("Your home does not understand this command.".to_owned()),
        }
    }

    async fn add(&self, code: &str, say: &Say) -> Result<String, String> {
        // Nothing is made for a code with a slip in it.
        code.parse::<SetupCode>()
            .map_err(|error| sentence(&error))?;
        if self.running().await.is_none() {
            self.started().await.map_err(|why| sentence(&why))?;
        }
        let matter = self.running().await.ok_or_else(stopped)?;
        if matter.is_adding() {
            say.say("Your home is adding another device at the moment. This one is next.");
        }
        say.say(
            "Your home looks for the device. This can take two minutes: leave it switched on, and \
             close to your router.",
        );
        let added = matter.add(code).await.map_err(|error| sentence(&error))?;
        drop(matter);
        let name = called(&added.name);
        let mut said = if added.entities.is_empty() {
            format!("{name} belongs to your home now.")
        } else {
            let lines = self.lines(&added.entities);
            format!("{name} is in your home now. In a rule it is called:{lines}")
        };
        if let Some(warning) = &added.warning {
            // Writing to a text does not fail.
            let _ = write!(said, "\n{}", sentence(warning));
        }
        Ok(said)
    }

    async fn list(&self) -> String {
        let (devices, left) = match self.running().await {
            Some(matter) => (matter.devices().await, matter.left_over()),
            None => (Vec::new(), Vec::new()),
        };
        if devices.is_empty() && left.is_empty() {
            return "There is no Matter device in your home yet: `cave-home matter add` with the \
                    code from its box brings one in."
                .to_owned();
        }
        let about = |device: &Device| {
            let how = if device.is_there {
                ""
            } else {
                " — cannot be reached"
            };
            let name = called(&device.name);
            if device.entities.is_empty() {
                // Nothing else can be said to remove it.
                format!("{name}{how}\n  {}   nothing to show", device.id)
            } else {
                format!("{name}{how}{}", self.lines(&device.entities))
            }
        };
        let mut parts: Vec<String> = devices.iter().map(about).collect();
        if !left.is_empty() {
            parts.push(format!(
                "These belong to a key your home does not have any more. If you have a saved copy \
                 of `{FILE_NAME}`, stop your home, put it back, and start your home again. \
                 Without one, remove each of them, reset the device, and add it again: then it has \
                 the name it comes with, and rules with that name work again.{}",
                self.lines(&left)
            ));
        }
        parts.join("\n")
    }

    /// The device that somebody calls `name`: one of its names in a rule, or its
    /// number if it has none.
    async fn find(&self, name: &str) -> Result<(RwLockReadGuard<'_, Matter>, Device), String> {
        let none = || {
            format!(
                "There is no Matter device with `{}` in your home: `cave-home matter devices` \
                 shows them.",
                one_line(name, LONGEST_NAME)
            )
        };
        let matter = self.running().await.ok_or_else(none)?;
        let mut device = matter.device_of(name).await;
        if device.is_none() {
            let all = matter.devices().await;
            device = all.into_iter().find(|device| device.id == name);
        }
        Ok((matter, device.ok_or_else(none)?))
    }

    /// Whether `name` is something of a device from an earlier key.
    async fn is_left_over(&self, name: &str) -> bool {
        let matter = self.running().await;
        matter.is_some_and(|matter| matter.left_over().iter().any(|one| one == name))
    }

    /// Says what is lost with a device, and changes nothing.
    async fn would_remove(&self, name: &str) -> Result<String, String> {
        if self.is_left_over(name).await {
            return Ok(format!(
                "This removes `{name}` from your home, and what else belonged to that device. The \
                 device itself does not hear that."
            ));
        }
        let (_, device) = self.find(name).await?;
        let name = called(&device.name);
        Ok(if device.entities.is_empty() {
            format!("This removes {name} from your home.")
        } else {
            let lines = self.lines(&device.entities);
            format!("This removes {name} from your home, with everything it has:{lines}")
        })
    }

    /// Remove what is left of a device from an earlier key, if `name` is that.
    async fn forget_left_over(&self, name: &str) -> Option<Vec<String>> {
        self.running().await?.forget_left_over(name)
    }

    async fn remove(&self, name: &str) -> Result<String, String> {
        if let Some(gone) = self.forget_left_over(name).await {
            return Ok(format!(
                "Not in your home any more: {}. Reset the device, as its manual says, before you \
                 add it again.",
                gone.join(", ")
            ));
        }
        let (matter, device) = self.find(name).await?;
        let name = called(&device.name);
        match matter.remove_device(&device.id).await {
            Ok(Removed::Everywhere) => Ok(format!(
                "{name} is not in your home any more. You can add it to another one."
            )),
            Ok(Removed::OnlyHere) => Ok(format!(
                "{name} is not in your home any more. The device itself has not heard that: reset \
                 it, as its manual says, before you use it again."
            )),
            Err(error @ (RemoveError::NotThere(_) | RemoveError::Stopped)) => Err(sentence(&error)),
        }
    }

    /// A line for each of `entities`: what it is called in a rule, and its name.
    fn lines(&self, entities: &[String]) -> String {
        let states = self.home.states();
        let mut lines = String::new();
        for id in entities {
            let name = states.get(id).and_then(|state| {
                let name = state.attributes.get("friendly_name")?.as_str()?;
                Some(one_line(name, LONGEST_NAME))
            });
            // Writing to a text does not fail.
            let _ = write!(lines, "\n  {id}   {}", name.unwrap_or_default());
        }
        lines
    }
}

fn stopped() -> String {
    "Your home has stopped in the meantime.".to_owned()
}

/// What a device calls itself.
fn called(name: &str) -> String {
    let name = one_line(name.trim(), LONGEST_NAME);
    if name.is_empty() {
        "A device without a name".to_owned()
    } else {
        name
    }
}

/// `text` for somebody who has asked, and not for a line of the log.
fn sentence(text: &impl ToString) -> String {
    let text = text.to_string();
    let mut signs = text.chars();
    let first = signs.next().into_iter().flat_map(char::to_uppercase);
    first.chain(signs).chain(['.']).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    fn read(text: &str) -> std::io::Result<(bool, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = MatterDevices::read(&mut reading, &HomeSettings::default());
        Ok((settings.is_some_and(|one| one.is_wanted), told(reading)))
    }

    #[test]
    fn a_section_with_nothing_in_it_is_enough() -> std::io::Result<()> {
        assert_eq!(read("")?, (false, Vec::new()));
        for text in ["matter:\n", "matter: {}\n"] {
            assert_eq!(read(text)?, (true, Vec::new()), "{text}");
        }
        for (text, expected) in [
            ("matter:\n  code: 1\n", "line 2: `code`"),
            ("matter: true\n", "line 1: "),
        ] {
            let (is_wanted, told) = read(text)?;
            assert!(!is_wanted, "{text}");
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].starts_with(expected), "{told:?}");
        }
        Ok(())
    }

    #[test]
    fn the_names_are_in_the_language_of_the_home() -> std::io::Result<()> {
        for (language, expected) in [
            (None, Language::English),
            (Some("de-AT"), Language::German),
            (Some("tr"), Language::Turkish),
            (Some("fr"), Language::English),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            let read = MatterDevices::read(&mut home_with("")?, &home);
            let read = read.map(|settings| settings.language);
            assert_eq!(read, Some(expected), "{language:?}");
        }
        Ok(())
    }

    #[test]
    fn a_device_has_a_name_that_fits_into_a_line() {
        assert_eq!(called(" Example\nLamp "), "Example Lamp");
        assert_eq!(called(" "), "A device without a name");
        assert_eq!(called(&"a".repeat(100)).chars().count(), 61);
        assert_eq!(sentence(&"it is damaged"), "It is damaged.");
    }
}
