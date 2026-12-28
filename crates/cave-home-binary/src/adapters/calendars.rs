// SPDX-License-Identifier: Apache-2.0
//! `calendar:`: the calendars of the home, each one that it keeps itself, a file in
//! its folder, an address on the internet, or several of these as one
//! ([`cave_home_calendar::home`]).
//!
//! Home Assistant asks for all but the last in a dialogue
//! (<https://www.home-assistant.io/integrations/local_calendar/>,
//! <https://www.home-assistant.io/integrations/remote_calendar/>), so the fields
//! are ours, `own` as well; `url`, `username` and `password` have their names from
//! there. Its own section `calendar` lists platforms, of which this home has `group`.
//!
//! The address of a private calendar is a secret. No message here says one,
//! whether it stands in `secrets.yaml` or not.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_calendar::home::{
    Address, CalendarConfig, Calendars as Running, CalendarsConfig, OFTEN, Source,
};
use cave_home_configuration::{Block, Expected, Node, Place};
use cave_home_core::util::slugify;
use cave_home_groups::{PLATFORM, platform};
use std::collections::BTreeSet;
use std::time::Duration;

pub struct Calendars;

impl Adapter for Calendars {
    const NAME: &'static str = "the calendars of your home";
    type Settings = CalendarsConfig;
    /// `None` in a home without calendars.
    type Running = Option<Running>;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<CalendarsConfig> {
        let read = |section: &Section<'_>| Some(calendars(section));
        let calendars = reading.section("calendar", read);
        let is_in_doubt = reading.is_in_doubt("calendar") || reading.has_nearly("calendar");
        if calendars.is_none() && is_in_doubt {
            return None;
        }
        // A home without them forgets those that it had.
        let calendars = calendars.unwrap_or_default();
        Some(CalendarsConfig { calendars })
    }

    async fn start(settings: &CalendarsConfig, with: &With) -> Result<Option<Running>, NotNow> {
        let started = if settings.calendars.is_empty() {
            Running::forget(&with.home).await.map(|()| None)
        } else {
            let started = Running::start(settings.clone(), with.home.clone()).await;
            started.map(Some)
        };
        started.map_err(|error| NotNow::Never(error.to_string()))
    }

    async fn stop(running: Option<Running>) {
        if let Some(running) = running {
            running.stop().await;
        }
    }
}

/// What a group of calendars is called when nobody gives it a name.
const GROUP: &str = "Calendar group";

fn calendars(section: &Section<'_>) -> Vec<CalendarConfig> {
    let mut ids = BTreeSet::new();
    let mut calendars = Vec::new();
    let mut in_groups: Vec<(Place, String)> = Vec::new();
    for node in section.items() {
        let is_group = platform(node) == Some(PLATFORM);
        let what = if is_group {
            "a group of calendars"
        } else {
            "a calendar"
        };
        let Some(block) = node.block(what, section.found) else {
            continue;
        };
        if let Some(field) = block.field("platform").filter(|_| !is_group) {
            let what = "calendars of a platform are not possible yet; many of them have an \
                        address for other programs, which works here behind `url`";
            section.found.problem(&field.place, what);
            continue;
        }
        // The id in the home comes from the name, as in Home Assistant.
        let read = |node: &Node| {
            let name = node.to_text()?.trim();
            let id = slugify(name);
            let expected = Expected::Said("a name with a letter or a digit in it");
            (!id.is_empty())
                .then(|| (id, name.to_owned()))
                .ok_or(expected)
        };
        let (name, source) = if is_group {
            let name = if block.field("name").is_some() {
                block.take("name", read)
            } else {
                Some((slugify(GROUP), GROUP.to_owned()))
            };
            block.unused(&["unique_id", "entity_namespace", "scan_interval"]);
            (name, members(&block, section, &mut in_groups))
        } else {
            (block.needed("name", read), source(&block, section))
        };
        let place = block.place().clone();
        block.finish();
        let (Some((id, name)), Some(source)) = (name, source) else {
            continue;
        };
        if !ids.insert(id.clone()) {
            let what = format!("there is a calendar with the name `{name}` above already");
            section.found.problem(&place, what);
            continue;
        }
        calendars.push(CalendarConfig { id, name, source });
    }
    // There are no others in the home. Those that are not there have no events.
    for (place, id) in in_groups {
        if !id.split_once('.').is_some_and(|(_, id)| ids.contains(id)) {
            let what = format!("there is no `{id}` among your calendars");
            section.found.note(&place, what);
        }
    }
    calendars
}

/// The calendars in a group, their ids in the home. Each goes to `all` as well,
/// with the place where it stands.
fn members(
    block: &Block<'_>,
    section: &Section<'_>,
    all: &mut Vec<(Place, String)>,
) -> Option<Source> {
    const SUCH_AS: &str = "names such as `calendar.family`";
    let entities = block.needed("entities", |node| Ok(node.clone()))?;
    let mut members = Vec::new();
    for item in entities.items() {
        let ids = section.found.value("entities", item, |item| {
            let text = item.to_text().map_err(|_| Expected::Said(SUCH_AS))?;
            let ids = text.split(',').map(|id| id.trim().to_lowercase());
            let ids: Vec<String> = ids.collect();
            let is_id = |id: &String| {
                let id = id.strip_prefix("calendar.").unwrap_or_default();
                !id.is_empty() && slugify(id) == id
            };
            let is_right = ids.iter().all(is_id);
            is_right.then_some(ids).ok_or(Expected::Said(SUCH_AS))
        });
        for id in ids.into_iter().flatten() {
            all.push((item.place.clone(), id.clone()));
            members.push(id);
        }
    }
    Some(Source::Group(members))
}

/// Where the calendar comes from: `own`, `file` or `url`.
fn source(block: &Block<'_>, section: &Section<'_>) -> Option<Source> {
    let every = block.take("minutes", minutes);
    let sign_in = ["username", "password"]
        .map(|name| block.take(name, |node| node.to_text().map(str::to_owned)));
    let (file, url) = (block.field("file"), block.field("url"));
    let text = file.and_then(|field| field.value.to_text().ok());
    if let (Some(field), Some(_)) = (file, text.filter(|text| text.contains("://"))) {
        let what = "an address belongs behind `url`, and not behind `file`";
        section.found.problem(&field.place, what);
        return None;
    }
    let own = match block.field("own") {
        Some(_) => block.take("own", Node::to_bool)?,
        None => false,
    };
    if own && (file.is_some() || url.is_some()) {
        let what = "a calendar of your own has neither `file` nor `url`";
        section.found.problem(block.place(), what);
        return None;
    }
    match (file, url) {
        (None, None) if own => Some(Source::Own),
        (Some(_), None) => {
            let path = block.take("file", |node| {
                let path = node.to_text()?.trim();
                let expected = Expected::Said("the name of a file, such as `family.ics`");
                (!path.is_empty()).then(|| path.into()).ok_or(expected)
            });
            path.map(Source::File)
        }
        (None, Some(field)) => {
            let text = block.take("url", |node| node.to_text().map(str::to_owned))?;
            // Whoever sees the address can read the calendar: the message does
            // not have it.
            let Ok(address) = Address::new(&text) else {
                let what = "`url` needs an address that begins with `https://`";
                section.found.problem(&field.place, what);
                return None;
            };
            let address = match sign_in {
                [Some(name), password] => {
                    address.with_sign_in(&name, &password.unwrap_or_default())
                }
                _ => address,
            };
            Some(Source::Internet { address, every })
        }
        (both, _) => {
            let what = if both.is_some() {
                "a calendar has either `file` or `url`"
            } else {
                "a calendar needs a `file` in the folder of your home, or the `url` of one on \
                 the internet, or `own: true` for one that you write yourself"
            };
            section.found.problem(block.place(), what);
            None
        }
    }
}

/// How long the home waits before it asks again.
fn minutes(node: &Node) -> Result<Duration, Expected> {
    let fewest = i64::try_from(OFTEN.as_secs() / 60).unwrap_or(i64::MAX);
    let minutes = node.to_whole(fewest..=7 * 24 * 60)?;
    Ok(Duration::from_secs(minutes.unsigned_abs() * 60))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<CalendarsConfig>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Calendars::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn files_and_addresses() -> TestResult {
        let text = "\
calendar:
  - name: Ay\u{15f}e ve Ben
    file: family.ics
  - name: Ours
    own: true
  - name: Bins
    url: webcal://example.org/bins.ics
    minutes: 360
calendar of the choir:
  name: Choir
  url: https://example.org/choir.ics
  username: ada
  password: geheim
";
        let (settings, told) = read(text)?;
        assert_eq!(told, [""; 0]);
        let calendar = |id: &str, name: &str, source| CalendarConfig {
            id: id.to_owned(),
            name: name.to_owned(),
            source,
        };
        let choir = Address::new("https://example.org/choir.ics")?.with_sign_in("ada", "geheim");
        assert_eq!(
            settings.ok_or("none")?.calendars,
            [
                calendar(
                    "ayse_ve_ben",
                    "Ay\u{15f}e ve Ben",
                    Source::File("family.ics".into())
                ),
                calendar("ours", "Ours", Source::Own),
                calendar(
                    "bins",
                    "Bins",
                    Source::Internet {
                        address: Address::new("https://example.org/bins.ics")?,
                        every: Some(Duration::from_secs(6 * 3600)),
                    }
                ),
                calendar(
                    "choir",
                    "Choir",
                    Source::Internet {
                        address: choir,
                        every: None,
                    }
                ),
            ]
        );
        Ok(())
    }

    #[test]
    fn several_calendars_can_be_one() -> TestResult {
        let text = "\
calendar:
  - {name: Family, file: family.ics}
  - platform: group
    name: Everything
    entities: [calendar.family, calendar.famly]
  - {platform: group, entities: \"calendar.everything, calendar.Family\"}
  - {platform: group, name: Wrong}
  - {platform: group, name: Lamps, entities: light.a, color: red}
";
        let (settings, told) = read(text)?;
        assert_eq!(settings, None);
        assert_eq!(
            told,
            [
                "line 5: there is no `calendar.famly` among your calendars",
                "line 7: a group of calendars needs `entities`",
                "line 8: `entities` needs names such as `calendar.family`, not `light.a`",
                "line 8: `color` is not a field of a group of calendars",
            ]
        );
        let right: String = text.split_inclusive('\n').take(6).collect();
        let (settings, told) = read(&right)?;
        assert_eq!(told.len(), 1);
        let calendars = settings.ok_or("none")?.calendars;
        let groups = calendars.iter().filter_map(|one| match &one.source {
            Source::Group(ids) => Some((one.id.as_str(), ids.join(" "))),
            _ => None,
        });
        let expected = [
            ("everything", "calendar.family calendar.famly".to_owned()),
            (
                "calendar_group",
                "calendar.everything calendar.family".to_owned(),
            ),
        ];
        assert_eq!(groups.collect::<Vec<_>>(), expected);
        Ok(())
    }

    #[test]
    fn a_home_without_calendars() -> TestResult {
        for text in ["", "calendar:\n", "calendar: []\n"] {
            let (settings, told) = read(text)?;
            let none = Some(CalendarsConfig::default());
            assert_eq!((settings, told), (none, Vec::new()), "{text}");
        }
        Ok(())
    }

    /// Whoever has only slipped in the name of the section does not want the home
    /// to forget its calendars.
    #[test]
    fn a_slip_in_the_name_of_the_section() -> TestResult {
        for text in [
            "calender:\n  - {name: Bins, file: a.ics}\n",
            "calendars: []\n",
        ] {
            assert_eq!(read(text)?.0, None, "{text}");
        }
        Ok(())
    }

    /// What is wrong is told by line, and an address in none of the lines.
    #[test]
    fn mistakes_about_calendars_are_told() -> TestResult {
        let text = "\
calendar:
  - {name: Bins, url: ftp://example.org/private-12345}
  - {name: Family}
  - {name: Both, file: a.ics, url: \"https://example.org/private-12345\"}
  - {name: Often, url: \"https://example.org/private-12345\", minutes: 1}
  - {file: a.ics}
  - {platform: caldav, url: \"https://example.org/private-12345\"}
  - {name: Choir, file: a.ics}
  - {name: choir, file: b.ics, color: red}
  - {name: Wrong, file: \"https://example.org/private-12345\"}
  - {name: Ours, own: true, file: a.ics}
  - {name: Mine, own: perhaps}
";
        let (settings, told) = read(text)?;
        assert_eq!(settings, None);
        assert_eq!(
            told,
            [
                "line 2: `url` needs an address that begins with `https://`",
                "line 3: a calendar needs a `file` in the folder of your home, or the `url` of \
                 one on the internet, or `own: true` for one that you write yourself",
                "line 4: a calendar has either `file` or `url`",
                "line 5: `minutes` needs a whole number from 15 to 10080, not `1`",
                "line 6: a calendar needs `name`",
                "line 7: calendars of a platform are not possible yet; many of them have an \
                 address for other programs, which works here behind `url`",
                "line 9: there is a calendar with the name `choir` above already",
                "line 9: `color` is not a field of a calendar",
                "line 10: an address belongs behind `url`, and not behind `file`",
                "line 11: a calendar of your own has neither `file` nor `url`",
                "line 12: `own` needs `true` or `false`, not `perhaps`",
            ]
        );
        Ok(())
    }
}
