// SPDX-License-Identifier: Apache-2.0
//! `homeassistant:`: where the home is, which time it goes by, and how it
//! speaks (<https://www.home-assistant.io/integrations/homeassistant/#editing-the-general-settings-in-yaml>,
//! `CORE_CONFIG_SCHEMA` in `core_config.py` of Home Assistant 2026.5.2).
//!
//! Where a home is, is nobody's business: a mistake in a number of its place is
//! told without the number.

use super::{HOME, Reading, Section};
use cave_home_automation::place::Place;
use cave_home_configuration::{Expected, Node};
use cave_home_hub::Clock;
use std::ops::RangeInclusive;

/// The settings of the home as a whole. What nobody has written is not there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HomeSettings {
    pub place: Option<Place>,
    /// How far around that place somebody is at home, in metres.
    pub radius: Option<f64>,
    /// The name of a time zone that there is.
    pub time_zone: Option<String>,
    /// As people write it: `de`, `en-GB`.
    pub language: Option<String>,
}

/// What Home Assistant has as well, and this home does nothing with yet.
const UNUSED: [&str; 17] = [
    "name",
    "country",
    "currency",
    "internal_url",
    "external_url",
    "customize",
    "customize_domain",
    "customize_glob",
    "packages",
    "media_dirs",
    "allowlist_external_dirs",
    "whitelist_external_dirs",
    "allowlist_external_urls",
    "auth_providers",
    "auth_mfa_modules",
    "webrtc",
    "debug",
];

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
            place,
            radius: block.take("radius", |node| {
                node.to_whole(metres())
                    .map(|metres| f64::from(metres as i32))
            }),
            time_zone: block.take("time_zone", |node| {
                let name = node.to_text()?;
                let zone = Clock::system().in_zone(name);
                zone.map(|_| name.to_owned()).map_err(|_| {
                    Expected::Said("the name of a time zone, such as `Europe/Istanbul`")
                })
            }),
            language: block.take("language", |node| node.to_text().map(str::to_owned)),
        };
        block.unused(&UNUSED);
        block.finish();
        settings
    }

    /// The clock the home goes by: that of the computer, in the time zone of the
    /// home if somebody has written one, and knowing where it stands.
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

/// How far around its middle a home can reach. No home is a hundred kilometres
/// wide.
const fn metres() -> RangeInclusive<i64> {
    1..=100_000
}
