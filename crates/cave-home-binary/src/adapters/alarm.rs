// SPDX-License-Identifier: Apache-2.0
//! `alarm_control_panel:` with the platform `manual`, the alarm of the house
//! ([`cave_home_alarm::home`]).
//!
//! Other alarms than that one this home does not know yet, and says so.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_alarm::home::{Alarms, AlarmsError, Config, PLATFORM, SECTION};

pub struct AlarmOfTheHouse;

impl Adapter for AlarmOfTheHouse {
    const NAME: &'static str = "the alarm of your house";
    const COMPONENT: Component = Component::Core;
    type Settings = Config;
    type Running = Alarms;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Config> {
        match reading.section(SECTION, |section| Some(alarms(section))) {
            Some(config) => Some(config),
            None if reading.is_in_doubt(SECTION) || reading.is_misspelt(SECTION) => {
                Some(Config::not_read())
            }
            // One that somebody has taken out leaves the home.
            None => Some(Config::default()),
        }
    }

    async fn start(settings: &Config, with: &With) -> Result<Alarms, NotNow> {
        let (home, settings) = (with.home.clone(), settings.clone());
        // It reads a file before it returns.
        let started = tokio::task::spawn_blocking(move || Alarms::start(settings, &home));
        let started = started
            .await
            .map_err(|error| NotNow::Never(error.to_string()))?;
        started.map_err(|error| match error {
            // Somebody can change that while the home runs.
            AlarmsError::Unreadable { .. } => NotNow::Later(Some(error.to_string())),
            error => NotNow::Never(error.to_string()),
        })
    }

    fn rules_are_there(running: &Alarms) {
        running.rules_are_there();
    }

    async fn stop(running: Alarms) {
        if let Err(error) = running.stop().await {
            log_line(&format!("how your alarm is could not be saved: {error}"));
        }
    }
}

fn alarms(section: &Section<'_>) -> Config {
    let (mut config, found) = (Config::default(), section.found);
    for item in section.items() {
        let platform = item.field("platform").and_then(|one| one.to_text().ok());
        match platform.map(str::trim) {
            Some(PLATFORM) => config.read(item, found),
            Some(other) => {
                let what = format!("your home does nothing with `{other}` in `{SECTION}` yet");
                found.note(&item.place, what);
            }
            None => {
                let what = format!("each alarm in `{SECTION}` needs `platform: {PLATFORM}`");
                found.problem(&item.place, what);
            }
        }
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<Config>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let config = AlarmOfTheHouse::read(&mut reading, &HomeSettings::default());
        Ok((config, told(reading)))
    }

    #[test]
    fn the_alarm_stands_beside_others_that_are_not_known() -> TestResult {
        let text = "\
alarm_control_panel:
  - platform: manual
    name: House
  - {platform: mqtt, name: Shed}
";
        let (config, told) = read(text)?;
        let ids = config.unwrap_or_default().ids();
        assert_eq!(ids, ["alarm_control_panel.house"]);
        let what = "your home does nothing with `mqtt` in `alarm_control_panel` yet";
        assert_eq!(told, [format!("line 4: {what}")]);
        for nothing in ["", "alarm_control_panel:\n", "alarm_control_panel: []\n"] {
            let (config, told) = read(nothing)?;
            assert_eq!((config, told), (Some(Config::default()), Vec::new()));
        }
        Ok(())
    }

    /// With a slip in it the alarm of before is not taken for one that somebody
    /// has taken out.
    #[test]
    fn an_alarm_with_a_mistake_is_not_forgotten() -> TestResult {
        for (text, expected) in [
            (
                "alarm_control_panel: {platform: manual, cod: 4711}\n",
                "line 1: `cod` is not a field of an alarm; did you mean `code`?",
            ),
            (
                "alarm_control_panel: {name: House, code: 4711}\n",
                "line 1: each alarm in `alarm_control_panel` needs `platform: manual`",
            ),
        ] {
            let (config, told) = read(text)?;
            assert_eq!(config, Some(Config::not_read()), "{text}");
            assert_eq!(told, [expected]);
        }
        let (config, _) = read("alarm_control_panle: {platform: manual}\n")?;
        assert_eq!(config, Some(Config::not_read()));
        Ok(())
    }
}
