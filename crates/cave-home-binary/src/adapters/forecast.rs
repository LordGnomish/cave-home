// SPDX-License-Identifier: Apache-2.0
//! `solar_forecast:`: what the roofs will make today and tomorrow. The fields of
//! a roof are those that people know from the dialogue of Home Assistant 2026.5.2
//! for its forecast; it has no section for that. This one asks nobody on the
//! internet, so it is not called after the service that Home Assistant asks.
//!
//! Where the home is stands in `homeassistant`.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_configuration::Value;
use cave_home_solar_forecast::home::{Roofs, SolarForecast, SolarForecastConfig};
use std::future::Future;

/// Where what was made today is kept, in the data folder.
const FILE_NAME: &str = "solar-forecast.json";

pub struct Forecast;

impl Adapter for Forecast {
    const NAME: &'static str = "the forecast for your roofs";
    type Settings = SolarForecastConfig;
    type Running = SolarForecast;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<SolarForecastConfig> {
        reading.section("solar_forecast", |section| settings(section, home))
    }

    fn start(
        settings: &SolarForecastConfig,
        with: &With,
    ) -> impl Future<Output = Result<SolarForecast, NotNow>> + Send {
        let config = SolarForecastConfig {
            file: Some(with.folder.join(FILE_NAME)),
            ..settings.clone()
        };
        let started = SolarForecast::start(config, &with.home);
        async {
            let mut forecast = started.map_err(|error| NotNow::Never(error.to_string()))?;
            // The rules, which are read next, find its sensors.
            forecast.first_look().await;
            Ok(forecast)
        }
    }

    async fn stop(running: SolarForecast) {
        running.stop().await;
    }
}

fn settings(section: &Section<'_>, home: &HomeSettings) -> Option<SolarForecastConfig> {
    let node = section.one()?;
    let Some(site) = house::site(home) else {
        let what = "the forecast needs the place of your home: write `latitude` and `longitude` \
                    into the section `homeassistant`";
        section.found.problem(&node.place, what);
        return None;
    };
    if matches!(node.value, Value::Nothing) {
        section.found.problem(&node.place, "`roofs` is missing");
        return None;
    }
    let text = section.text_of(node);
    match Roofs::from_text_at(text.as_str(), site) {
        Ok(roofs) => Some(SolarForecastConfig {
            language: house::language(home),
            ..SolarForecastConfig::of(roofs)
        }),
        Err(problem) => {
            let place = text.place(problem.line);
            section.found.problem(place, text.hide(&problem.what));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_automation::place::Place;
    use cave_home_energy::Lang;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    type Read = (Option<SolarForecastConfig>, Vec<String>);

    const ROOF: &str = "solar_forecast:
  roofs:
    - name: South
      modules_power: 6200
      declination: 30
      azimuth: 180
  production: sensor.roof_total_energy
";

    fn read(text: &str, place: Option<Place>) -> std::io::Result<Read> {
        let mut reading = home_with(text)?;
        let home = HomeSettings {
            place,
            language: Some("tr".to_owned()),
            ..HomeSettings::default()
        };
        let settings = Forecast::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_roof_is_where_the_home_is() -> TestResult {
        let (settings, told) = read(ROOF, Some(Place::new(41.0, 29.0, 0.0)?))?;
        assert_eq!(told, [""; 0]);
        let settings = settings.ok_or("no roof")?;
        assert_eq!(settings.language, Lang::Tr);
        let roofs = settings.roofs;
        assert!((roofs.site.latitude_deg() - 41.0).abs() < f64::EPSILON);
        assert!((roofs.site.longitude_deg() - 29.0).abs() < f64::EPSILON);
        assert_eq!(roofs.roofs.len(), 1);
        assert_eq!(roofs.production, ["sensor.roof_total_energy"]);
        Ok(())
    }

    #[test]
    fn what_is_wrong_is_told_with_its_line() -> TestResult {
        let place = Place::new(41.0, 29.0, 0.0)?;
        let steep = ROOF.replace("declination: 30", "declination: 95");
        for (text, place, expected) in [
            (
                ROOF,
                None,
                "line 2: the forecast needs the place of your home",
            ),
            (&*steep, Some(place), "line 5: `declination` "),
            (
                "solar_forecast:\n",
                Some(place),
                "line 1: `roofs` is missing",
            ),
            (
                "solar_forecast:\n  roofs: []\n",
                Some(place),
                "line 2: a list of roofs is expected here",
            ),
        ] {
            let (settings, told) = read(text, place)?;
            assert_eq!(settings, None);
            assert!(told[0].starts_with(expected), "{told:?}");
        }
        Ok(())
    }
}
