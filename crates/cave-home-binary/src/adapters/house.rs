// SPDX-License-Identifier: Apache-2.0
//! What several adapters read in the same way: where a device in the house is,
//! how often it is asked, and what the home as a whole says about itself.

use crate::configuration::HomeSettings;
use cave_home_configuration::{Block, Findings};
use cave_home_energy::{Address, Lang, Pace};
use cave_home_solar_forecast::Site;
use std::time::Duration;

/// The address in `host` and `port`. Without a port it is `usual`, as it is with
/// one behind the `host`.
///
/// What stands there is not repeated: people copy addresses with a password in
/// them from their browser.
pub fn address(block: &Block<'_>, usual: u16, found: &Findings) -> Option<Address> {
    let port = block.take("port", |node| node.to_whole(1..=65_535));
    let port = port.and_then(|port| u16::try_from(port).ok());
    let Some(field) = block.field("host") else {
        found.problem(
            block.place(),
            "`host` is missing: the address of the device",
        );
        return None;
    };
    let place = &field.value.place;
    let host = field.value.to_text().unwrap_or_default();
    let Ok(address) = Address::read(host, port.unwrap_or(usual)) else {
        let what = if host.contains('@') {
            "`host` is the address alone, such as `192.0.2.10`, without a name and a password"
        } else {
            "`host` needs the address of a device in your home, such as `192.0.2.10`"
        };
        found.problem(place, what);
        return None;
    };
    if port.is_some_and(|port| port != address.port()) {
        let what = "`host` has another port behind it than the one in `port`";
        found.problem(place, what);
        return None;
    }
    Some(address)
}

/// How long the home waits for the device, and how often it asks: every ten
/// seconds, or as `scan_interval` says.
pub fn pace(block: &Block<'_>) -> Pace {
    let usual = Pace::default();
    let seconds = block.take("scan_interval", |node| node.to_whole(1..=3600));
    let seconds = seconds.and_then(|seconds| u64::try_from(seconds).ok());
    Pace {
        poll: seconds.map_or(usual.poll, Duration::from_secs),
        ..usual
    }
}

/// The language of the names of new sensors.
pub fn language(home: &HomeSettings) -> Lang {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    match language.to_ascii_lowercase().as_str() {
        "de" => Lang::De,
        "tr" => Lang::Tr,
        _ => Lang::En,
    }
}

/// Where the sun shines on the home, if somebody has said where it is.
pub fn site(home: &HomeSettings) -> Option<Site> {
    let place = home.place?;
    Site::new(place.latitude(), place.longitude()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_of_the_home_is_that_of_the_names() {
        for (language, expected) in [
            (None, Lang::En),
            (Some("de"), Lang::De),
            (Some("de-AT"), Lang::De),
            (Some("TR"), Lang::Tr),
            (Some("fr"), Lang::En),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            assert_eq!(super::language(&home), expected, "{language:?}");
        }
    }
}
