// SPDX-License-Identifier: Apache-2.0
//! `dwd_weather_warnings:`: official warnings of the weather for a region in
//! Germany ([`cave_home_weather::warnings`]), for a household that asks for them.
//!
//! The section and `region_identifier` have their names from Home Assistant, which
//! asks for them in a dialogue
//! (<https://www.home-assistant.io/integrations/dwd_weather_warnings/>). There the
//! region can also come from where a phone is; here nothing of the kind leaves the
//! house.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_configuration::{Expected, Node};
use cave_home_energy::Lang as HomeLang;
use cave_home_weather::warnings::{Lang, Region, Warnings, WarningsConfig};

const SECTION: &str = "dwd_weather_warnings";

pub struct WeatherWarnings;

impl Adapter for WeatherWarnings {
    const NAME: &'static str = "the warnings of the weather";
    /// `None` for a household that does not want them.
    type Settings = Option<WarningsConfig>;
    type Running = Option<Warnings>;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Self::Settings> {
        let regions = reading.section(SECTION, |section| Some(regions(section)));
        if regions.is_none() && (reading.is_in_doubt(SECTION) || reading.has_nearly(SECTION)) {
            return None;
        }
        let regions = regions.filter(|regions| !regions.is_empty());
        Some(regions.map(|regions| WarningsConfig {
            language: match house::language(home) {
                HomeLang::De => Lang::De,
                HomeLang::Tr => Lang::Tr,
                HomeLang::En => Lang::En,
            },
            ..WarningsConfig::new(regions)
        }))
    }

    async fn start(settings: &Self::Settings, with: &With) -> Result<Self::Running, NotNow> {
        let started = match settings {
            Some(config) => Warnings::start(config.clone(), with.home.clone())
                .await
                .map(Some),
            None => Warnings::forget(&with.home).await.map(|()| None),
        };
        started.map_err(|error| NotNow::Never(error.to_string()))
    }

    async fn stop(running: Self::Running) {
        if let Some(running) = running {
            running.stop().await;
        }
    }
}

fn regions(section: &Section<'_>) -> Vec<Region> {
    let mut regions = Vec::new();
    for node in section.items() {
        let Some(block) = node.block("a region", section.found) else {
            continue;
        };
        let region = block.needed("region_identifier", region);
        let place = block.place().clone();
        block.finish();
        let Some(region) = region else { continue };
        if regions.contains(&region) {
            let what = "this region stands above already";
            section.found.problem(&place, what);
        } else {
            regions.push(region);
        }
    }
    regions
}

/// A name, or a number with or without quotes.
fn region(node: &Node) -> Result<Region, Expected> {
    let expected =
        Expected::Said("the name or the number of a region, such as `Zwiesel` or `809276148`");
    Region::new(node.to_text()?).map_err(|_| expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// What the settings say, if that is clear, and what was told.
    type Read = (Option<Option<WarningsConfig>>, Vec<String>);

    fn read(text: &str) -> std::io::Result<Read> {
        let mut reading = home_with(text)?;
        let home = HomeSettings {
            language: Some("tr-TR".to_owned()),
            ..HomeSettings::default()
        };
        let settings = WeatherWarnings::read(&mut reading, &home);
        Ok((settings, told(reading)))
    }

    #[test]
    fn regions_of_a_household() -> TestResult {
        for (text, expected) in [
            (
                "dwd_weather_warnings:\n  region_identifier: Zwiesel\n",
                &["Zwiesel"][..],
            ),
            (
                "dwd_weather_warnings: {region_identifier: 809276148}\n",
                &["809276148"],
            ),
            (
                "dwd_weather_warnings:\n  - region_identifier: \"809276148\"\n  \
                 - region_identifier: Forggensee\n",
                &["809276148", "Forggensee"],
            ),
        ] {
            let regions = expected.iter().map(|region| Region::new(region));
            let config = WarningsConfig {
                language: Lang::Tr,
                ..WarningsConfig::new(regions.collect::<Result<_, _>>()?)
            };
            assert_eq!(read(text)?, (Some(Some(config)), Vec::new()), "{text}");
        }
        Ok(())
    }

    /// Nobody is asked, and a home that had warnings forgets them.
    #[test]
    fn a_household_that_does_not_want_them() -> TestResult {
        for text in ["", "dwd_weather_warnings:\n", "dwd_weather_warnings: []\n"] {
            assert_eq!(read(text)?, (Some(None), Vec::new()), "{text}");
        }
        Ok(())
    }

    /// With a mistake it is not clear what the household wants, and nothing is
    /// forgotten.
    #[test]
    fn mistakes_are_told() -> TestResult {
        let text = "\
dwd_weather_warnings:
  - {region_identifier: \"\"}
  - {region_identifier: [1]}
  - {region_name: Zwiesel}
  - {region_identifier: Zwiesel}
  - {region_identifier: Zwiesel}
  - {region_identifier: Forggensee, region_device_tracker: device_tracker.phone}
";
        let (settings, told) = read(text)?;
        assert_eq!(settings, None);
        assert_eq!(
            told,
            [
                "line 2: `region_identifier` needs the name or the number of a region, such as \
                 `Zwiesel` or `809276148`, not ``",
                "line 3: `region_identifier` needs a text, not a list",
                "line 4: a region needs `region_identifier`",
                "line 4: `region_name` is not a field of a region",
                "line 6: this region stands above already",
                "line 7: `region_device_tracker` is not a field of a region",
            ]
        );
        assert_eq!(read("dwd_weather_warning: {}\n")?.0, None);
        Ok(())
    }
}
