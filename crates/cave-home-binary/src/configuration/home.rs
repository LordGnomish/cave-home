// SPDX-License-Identifier: Apache-2.0
//! `homeassistant:`: what the home is called, where it is, which time it goes by,
//! and how it speaks (<https://www.home-assistant.io/integrations/homeassistant/#editing-the-general-settings-in-yaml>,
//! `CORE_CONFIG_SCHEMA` in `core_config.py` of Home Assistant). The fields are those
//! of the release that cave-home-configuration follows.
//!
//! Where a home is, is nobody's business: a mistake in a number of its place is
//! told without the number.

use super::{HOME, Reading, Section};
use crate::encryption::host_in;
use cave_home_automation::place::Place;
use cave_home_configuration::{Expected, Node};
use cave_home_hub::Clock;
use cave_home_tls::Name;

/// The settings of the home as a whole. What nobody has written is not there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HomeSettings {
    /// What the household calls it. The page says so to everybody who opens it.
    pub name: Option<String>,
    pub place: Option<Place>,
    /// How far around that place somebody is at home, in metres.
    pub radius: Option<f64>,
    /// The name of a time zone that there is.
    pub time_zone: Option<String>,
    /// As people write it: `de`, `en-GB`.
    pub language: Option<String>,
    /// The names in the addresses of its page, `internal_url` and `external_url`.
    pub names: Vec<Name>,
}

/// What Home Assistant has as well, and this home does nothing with yet.
const UNUSED: [&str; 15] = [
    "country",
    "currency",
    "customize",
    "customize_domain",
    "customize_glob",
    "media_dirs",
    "allowlist_external_dirs",
    "whitelist_external_dirs",
    "allowlist_external_urls",
    "auth_providers",
    "auth_mfa_modules",
    "webrtc",
    "debug",
    // Home Assistant had these two once, and takes them without a word.
    "temperature_unit",
    "legacy_templates",
];

/// The languages that Home Assistant knows, without the country behind some of them.
const LANGUAGES: [&str; 60] = [
    "af", "ar", "bg", "bn", "bs", "ca", "cs", "cy", "da", "de", "el", "en", "eo", "es", "et", "eu",
    "fa", "fi", "fr", "fy", "ga", "gl", "gsw", "he", "hi", "hr", "hu", "hy", "id", "is", "it",
    "ja", "ka", "ko", "lb", "lt", "lv", "mk", "ml", "ms", "nb", "nl", "nn", "pl", "pt", "ro", "ru",
    "sk", "sl", "sq", "sr", "sv", "ta", "te", "th", "tr", "uk", "ur", "vi", "zh",
];

/// Those that this home speaks.
const SPOKEN: [&str; 3] = ["en", "de", "tr"];

/// How far around its middle a home can reach, in metres. No home is wider.
const WIDEST: f64 = 100_000.0;

/// The first word of the only system of units there is here.
const METRIC: &str = "metric";

impl HomeSettings {
    /// What the household has written about the home.
    pub fn read(reading: &mut Reading) -> Self {
        let read = reading.section(HOME, |section| Some(Self::from_section(section)));
        read.unwrap_or_default()
    }

    fn from_section(section: &Section<'_>) -> Self {
        let block = section
            .one()
            .and_then(|node| node.block("your home", section.found));
        let Some(block) = block else {
            return Self::default();
        };
        let angle = |name: &'static str, most: f64| {
            let field = block.field(name)?;
            let angle = field.value.to_number().ok();
            let angle = angle.filter(|angle| (-most..=most).contains(angle));
            if angle.is_none() {
                let what = format!(
                    "`{name}` needs a number from -{most} to {most}, with a point and not with a \
                     comma"
                );
                section.found.problem(&field.value.place, what);
            }
            angle
        };
        let angles = [angle("latitude", 90.0), angle("longitude", 180.0)];
        let height = block.take("elevation", Node::to_number).unwrap_or_default();
        // One without the other is told; a wrong one has been already.
        let names = ["latitude", "longitude"].map(|name| block.field(name).is_some());
        for (name, is_missing) in [
            ("latitude", names == [false, true]),
            ("longitude", names == [true, false]),
        ] {
            if is_missing {
                let what = format!("the place of your home needs `{name}` as well");
                section.found.problem(block.place(), what);
            }
        }
        let place = match angles {
            [Some(latitude), Some(longitude)] => Place::new(latitude, longitude, height).ok(),
            _ => None,
        };
        let systems = [METRIC, "us_customary", "imperial"];
        let units = block.take("unit_system", |node| node.to_word(&systems));
        if let (Some(units), Some(field)) = (units, block.field("unit_system")) {
            if units != METRIC {
                let what = format!("your home knows metric units only, and not `{units}` yet");
                section.found.note(&field.place, what);
            }
        }
        let settings = Self {
            name: block.take("name", |node| node.to_text().map(str::to_owned)),
            place,
            radius: block.take("radius", |node| {
                let metres = node.to_number().ok();
                let metres = metres.filter(|metres| (1.0..=WIDEST).contains(metres));
                metres.ok_or(Expected::Said("a number of metres from 1 to 100000"))
            }),
            time_zone: block.take("time_zone", |node| {
                let name = node.to_text()?;
                let zone = Clock::system().in_zone(name);
                zone.map(|_| name.to_owned()).map_err(|_| {
                    Expected::Said("the name of a time zone, such as `Europe/Istanbul`")
                })
            }),
            language: block.take("language", |node| {
                let language = node.to_text()?;
                let code = code_of(language);
                let is_known = LANGUAGES.contains(&code.as_str());
                let what = "the code of a language, such as `en`, `de` or `tr`";
                is_known
                    .then(|| language.to_owned())
                    .ok_or(Expected::Said(what))
            }),
            names: ["internal_url", "external_url"]
                .into_iter()
                .filter_map(|name| {
                    block.take(name, |node| {
                        let what = "the address of your page, such as `https://home.example.org`";
                        host_in(node.to_text()?.trim()).ok_or(Expected::Said(what))
                    })
                })
                .collect(),
        };
        let language = settings.language.as_deref();
        let not_spoken = language.filter(|language| !SPOKEN.contains(&code_of(language).as_str()));
        if let (Some(language), Some(field)) = (not_spoken, block.field("language")) {
            let what = format!("your home does not speak `{language}` yet; its words are English");
            section.found.note(&field.place, what);
        }
        block.unused(&UNUSED);
        block.finish();
        settings
    }

    /// The clock the home goes by: that of the computer, in the time zone of the
    /// home if somebody has written one, and knowing where it stands.
    #[must_use]
    pub fn clock(&self) -> Clock {
        let clock = self
            .time_zone
            .as_ref()
            .map_or_else(|| Ok(Clock::system()), |zone| Clock::system().in_zone(zone));
        let clock = clock.unwrap_or_else(|_| Clock::system());
        clock.set_place(self.place);
        clock
    }
}

/// The language in `de-AT` or `en_GB`, without the country.
fn code_of(language: &str) -> String {
    let code = language.split(['-', '_']).next().unwrap_or_default();
    code.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::super::testing::{home_with, told};
    use super::*;
    use serde_json::Value as Json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The settings in a section with these fields, and what is said about them.
    fn read(fields: &str) -> std::io::Result<(HomeSettings, Vec<String>)> {
        let mut reading = home_with(&format!("homeassistant: {{{fields}}}\n"))?;
        let settings = HomeSettings::read(&mut reading);
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_home_has_a_name_a_place_a_time_zone_and_a_language() -> TestResult {
        let fields = "name: Casa Ada, latitude: -33.86, longitude: \"151.21\", elevation: 58, \
                      radius: 40, time_zone: Australia/Sydney, language: en-GB, unit_system: \
                      Metric, external_url: \"https://home.example.org:8123\"";
        let expected = HomeSettings {
            name: Some("Casa Ada".to_owned()),
            place: Some(Place::new(-33.86, 151.21, 58.0)?),
            radius: Some(40.0),
            time_zone: Some("Australia/Sydney".to_owned()),
            language: Some("en-GB".to_owned()),
            names: vec!["home.example.org".parse()?],
        };
        let (settings, told) = read(fields)?;
        assert_eq!(settings, expected);
        assert_eq!(told, [""; 0]);
        let clock = settings.clock();
        assert_eq!(clock.zone(), Some("Australia/Sydney"));
        assert_eq!(clock.place(), expected.place);

        let (settings, _) = read("")?;
        assert_eq!(settings, HomeSettings::default());
        assert_eq!(settings.clock().zone(), Clock::system().zone());
        assert_eq!(settings.clock().place(), None);
        Ok(())
    }

    /// The home does not know half a place, and nobody reads a number of it in
    /// the log.
    #[test]
    fn what_is_wrong_about_the_place_is_told_without_it() -> TestResult {
        for (fields, expected) in [
            (
                "latitude: 48.21",
                "line 1: the place of your home needs `longitude` as well",
            ),
            (
                "longitude: 16.37",
                "line 1: the place of your home needs `latitude` as well",
            ),
            (
                "latitude: 90.01, longitude: 16.37",
                "line 1: `latitude` needs a number from -90 to 90, with a point and not with a \
                 comma",
            ),
            (
                "latitude: 48.21, longitude: -180.5",
                "line 1: `longitude` needs a number from -180 to 180, with a point and not with a \
                 comma",
            ),
        ] {
            let (settings, told) = read(fields)?;
            assert_eq!(settings.place, None, "{fields}");
            assert_eq!(told, [expected], "{fields}");
        }
        Ok(())
    }

    /// What Home Assistant makes of each field with several things behind it
    /// (`tools/compare.py`), from the release that the settings follow.
    fn answers() -> Result<Json, Box<dyn std::error::Error>> {
        let manifest = include_str!("../../../cave-home-configuration/parity.manifest.toml");
        let mut lines = manifest.lines();
        let release = lines.find_map(|line| line.strip_prefix("upstream_release = "));
        let release = release.and_then(|line| line.split("home-assistant/core ").nth(1));
        let release = release.and_then(|rest| rest.split(',').next());
        let from = format!(
            "Home Assistant {} (Apache-2.0)",
            release.ok_or("no release")?
        );
        let mut answers: Json =
            serde_json::from_str(include_str!("../../tests/compared/home.json"))?;
        assert_eq!(answers["from"], from);
        Ok(answers["cases"].take())
    }

    /// What is taken there and is a mistake here, or the other way round.
    const OTHERWISE: [(&str, &str); 2] = [
        // Nobody would ever be at home by their position.
        ("radius", "0"),
        // Nobody can mean something else.
        ("unit_system", "\"Metric\""),
    ];

    /// The fields are those of Home Assistant, and what it takes or refuses behind them
    /// is a mistake here as well. Of what the home does nothing with it knows the names.
    #[test]
    fn every_field_takes_what_home_assistant_takes() -> TestResult {
        let answers = answers()?;
        for (name, values) in answers.as_object().ok_or("no fields")? {
            let is_used = !UNUSED.contains(&name.as_str());
            for value in values.as_array().into_iter().flatten() {
                let written = &value["written"];
                if name == "languages" {
                    continue;
                }
                let other = match name.as_str() {
                    "latitude" => ", longitude: 16.37",
                    "longitude" => ", latitude: 48.21",
                    _ => "",
                };
                let fields = format!("{name}: {written}{other}");
                let mut reading = home_with(&format!("homeassistant: {{{fields}}}\n"))?;
                let settings = HomeSettings::read(&mut reading);
                let is_wrong = !reading.partly.is_empty();
                let is_refused = value["refused"] == Json::Bool(true) && is_used;
                let is_otherwise = OTHERWISE.contains(&(name.as_str(), &written.to_string()));
                let told = told(reading);
                assert_eq!(is_wrong != is_refused, is_otherwise, "{fields}: {told:#?}");
                let there = &value["is"];
                let is_it = |ours: Option<f64>| {
                    let there = there.as_f64().or_else(|| there.as_str()?.parse().ok());
                    // Whole metres are enough there.
                    let both = ours.zip(there);
                    both.is_some_and(|(ours, there)| (ours - there).abs() < 1.0)
                };
                let place = settings.place;
                let is_same = match name.as_str() {
                    _ if is_wrong || is_refused => continue,
                    "latitude" => is_it(place.map(|place| place.latitude())),
                    "longitude" => is_it(place.map(|place| place.longitude())),
                    "radius" => is_it(settings.radius),
                    "time_zone" => settings.time_zone.as_deref() == there.as_str(),
                    "language" => settings.language.as_deref() == there.as_str(),
                    // `yes` is `True` there, and the word that somebody has written here.
                    "name" => {
                        let ours = settings.name.unwrap_or_default();
                        there
                            .as_str()
                            .is_some_and(|there| ours.eq_ignore_ascii_case(there))
                    }
                    _ => true,
                };
                assert!(is_same, "{fields}: {there}");
            }
        }
        Ok(())
    }

    /// The home says when it does not speak a language, and when there is none like it.
    #[test]
    fn a_language_is_one_that_there_is() -> TestResult {
        let answers = answers()?;
        let there = answers["languages"].as_array().into_iter().flatten();
        let there = there.filter_map(Json::as_str);
        let mut there: Vec<&str> = there.filter_map(|code| code.split('-').next()).collect();
        there.dedup();
        assert_eq!(there, LANGUAGES);
        for (language, expected) in [
            ("de", None),
            ("de-AT", None),
            ("TR", None),
            ("en_GB", None),
            (
                "fr",
                Some("line 1: your home does not speak `fr` yet; its words are English"),
            ),
            (
                "deutsch",
                Some(
                    "line 1: `language` needs the code of a language, such as `en`, `de` or `tr`, \
                     not `deutsch`",
                ),
            ),
        ] {
            let (settings, told) = read(&format!("language: {language}"))?;
            assert_eq!(told, expected.map(str::to_owned).as_slice(), "{language}");
            let is_known = language != "deutsch";
            assert_eq!(settings.language.is_some(), is_known, "{language}");
        }
        Ok(())
    }

    #[test]
    fn units_and_a_width_that_a_home_does_not_have_are_told() -> TestResult {
        let (settings, told) = read("radius: 0, unit_system: us_customary, time_zone: Mars")?;
        assert_eq!(settings, HomeSettings::default());
        assert_eq!(
            told,
            [
                "line 1: `radius` needs a number of metres from 1 to 100000, not `0`",
                "line 1: your home knows metric units only, and not `us_customary` yet",
                "line 1: `time_zone` needs the name of a time zone, such as `Europe/Istanbul`, \
                 not `Mars`",
            ]
        );
        Ok(())
    }
}
