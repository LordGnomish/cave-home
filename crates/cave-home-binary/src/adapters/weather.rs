// SPDX-License-Identifier: Apache-2.0
//! `weather:`: the weather at the home ([`cave_home_weather`]), for a household
//! that asks for it.
//!
//! Home Assistant has a dialogue for this
//! (<https://www.home-assistant.io/integrations/met/>) and asks for the weather in
//! every new home. This home asks nobody before its settings name the service and
//! say whom it can reach: MET Norway wants to know that, and wants its terms to be
//! accepted. So both fields are ours, and neither has a value of its own.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_configuration::Expected;
use cave_home_weather::{Contact, Weather, WeatherConfig, WeatherError};

/// The services that a home can ask: the Norwegian Meteorological Institute.
const SERVICES: [&str; 1] = ["met.no"];

pub struct Sky;

impl Adapter for Sky {
    const NAME: &'static str = "the weather";
    /// `None` for a household that does not want it.
    type Settings = Option<WeatherConfig>;
    type Running = Option<Weather>;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Self::Settings> {
        let config = reading.section("weather", |section| {
            let config = weather(section)?;
            let nowhere = section.nodes.first().filter(|_| home.place.is_none());
            if let Some(node) = nowhere {
                // It is no mistake in this section.
                let what = "your home does not know where it is, and so not which weather it \
                            has — give it its latitude and longitude in `homeassistant`";
                section.found.note(&node.place, what);
            }
            Some(config)
        });
        // Nobody can be asked then, and nothing is forgotten.
        if config.is_some() && home.place.is_none() {
            return None;
        }
        let is_in_doubt = reading.is_in_doubt("weather") || reading.has_nearly("weather");
        (config.is_some() || !is_in_doubt).then_some(config)
    }

    async fn start(settings: &Self::Settings, with: &With) -> Result<Self::Running, NotNow> {
        let started = match settings {
            Some(config) => Weather::start(config.clone(), with.home.clone())
                .await
                .map(Some),
            None => Weather::forget(&with.home).await.map(|()| None),
        };
        started.map_err(|error| NotNow::Never(error.to_string()))
    }

    async fn stop(running: Self::Running) {
        if let Some(running) = running {
            running.stop().await;
        }
    }
}

fn weather(section: &Section<'_>) -> Option<WeatherConfig> {
    let node = section.one()?;
    // The section of Home Assistant lists platforms.
    if let Some(platform) = node.items().iter().find_map(|one| one.field("platform")) {
        let what = "the weather of a platform is not possible; your home can ask the service \
                    `met.no`, which needs `service` and `contact`";
        section.found.problem(&platform.place, what);
        return None;
    }
    let block = node.block("the weather", section.found)?;
    let service = block.needed("service", |node| node.to_word(&SERVICES));
    let contact = block.needed("contact", |node| {
        let expected =
            Expected::Said("a mail address at which the service can reach you, or a page");
        match Contact::new(node.to_text()?) {
            Ok(contact) => Ok(Some(contact)),
            Err(error @ WeatherError::Example(_)) => {
                section.found.problem(&node.place, error.to_string());
                Ok(None)
            }
            Err(_) => Err(expected),
        }
    });
    block.finish();
    service?;
    Some(WeatherConfig::new(contact??))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_automation::place::Place;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// What the settings say, if that is clear, and what was told.
    type Read = (Option<Option<WeatherConfig>>, Vec<String>);

    fn read(text: &str) -> std::io::Result<Read> {
        let mut reading = home_with(text)?;
        let home = HomeSettings {
            place: Place::new(59.91, 10.75, 0.0).ok(),
            ..HomeSettings::default()
        };
        let settings = Sky::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_household_that_asks_for_the_weather() -> TestResult {
        let (settings, told) =
            read("weather:\n  service: met.no\n  contact: ada@home.example.org\n")?;
        let expected = WeatherConfig::new(Contact::new("ada@home.example.org")?);
        assert_eq!((settings, told), (Some(Some(expected)), Vec::new()));
        Ok(())
    }

    /// Nobody is asked, and a home that had the weather forgets it.
    #[test]
    fn a_household_that_does_not() -> TestResult {
        assert_eq!(read("")?, (Some(None), Vec::new()));
        Ok(())
    }

    /// Nobody is asked then either. Whether there is to be weather is not clear, so
    /// nothing is forgotten.
    #[test]
    fn settings_that_do_not_say_enough() -> TestResult {
        for (text, expected) in [
            (
                "weather: {service: met.no}\n",
                &["line 1: the weather needs `contact`"][..],
            ),
            (
                "weather: {contact: ada@home.example.org}\n",
                &["line 1: the weather needs `service`"],
            ),
            (
                "weather:\n  service: yr\n  contact: somebody\n",
                &[
                    "line 2: `service` cannot be `yr`; it can be `met.no`",
                    "line 3: `contact` needs a mail address at which the service can reach you, \
                     or a page, not `somebody`",
                ],
            ),
            (
                "weather: {service: met.no, contact: somebody@example.org}\n",
                &[
                    "line 1: nobody can be reached at an address of `example.org`, which is only \
                   an example — write your own mail address, or the address of your own page",
                ],
            ),
            (
                "weather:\n  - platform: template\n",
                &[
                    "line 2: the weather of a platform is not possible; your home can ask the \
                   service `met.no`, which needs `service` and `contact`",
                ],
            ),
        ] {
            let (settings, told) = read(text)?;
            assert_eq!(told, expected, "{text}");
            assert_eq!(settings, None, "{text}");
        }
        assert_eq!(read("wether: {}\n")?.0, None);
        Ok(())
    }
}
