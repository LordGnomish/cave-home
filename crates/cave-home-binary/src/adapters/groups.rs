// SPDX-License-Identifier: Apache-2.0
//! `group:`, and the platform `group` in the sections of the kinds that have it,
//! as in Home Assistant ([`cave_home_groups`]).
//!
//! In the section of a kind, `light:` say, there can be things of other platforms.
//! This home has none of these yet, and says so.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading, Section, elsewhere};
use cave_home_groups::{Config, PLATFORM, platform, sections};
use std::future::ready;

pub struct Groups;

const GROUP: &str = "group";
const NOTIFY: &str = "notify";

impl Adapter for Groups {
    const NAME: &'static str = "the part with your groups";
    const COMPONENT: Component = Component::Core;
    type Settings = Config;
    type Running = cave_home_groups::Groups;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Config> {
        let mut read = |name, others: &Config| {
            let config = reading.section(name, |section| Some(groups(name, section, others)));
            let is_not_read = config.is_none() && reading.is_in_doubt(name);
            let mut config = config.unwrap_or_default();
            if is_not_read {
                config.is_not_read(name);
            }
            config
        };
        let mut others = Config::default();
        for name in sections().into_iter().chain([NOTIFY]) {
            others = others.and(read(name, &Config::default()));
        }
        // What stands in `group:` can have groups of all other sections in it, and
        // none of these has one of `group:`.
        Some(read(GROUP, &others).and(others))
    }

    fn start(
        settings: &Config,
        with: &With,
    ) -> impl Future<Output = Result<Self::Running, NotNow>> + Send {
        let started = Self::Running::start(settings.clone(), &with.home);
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    async fn stop(running: Self::Running) {
        running.stop();
    }
}

/// What is in the section `name`, where `others` are the groups of other sections.
fn groups(name: &'static str, section: &Section<'_>, others: &Config) -> Config {
    let (mut config, found) = (Config::default(), section.found);
    if name == GROUP {
        config.read_groups(&section.nodes, found);
        config.finish(others, found);
        return config;
    }
    let mut has_any = false;
    for item in section.items() {
        match platform(item) {
            Some(PLATFORM) if name == NOTIFY => {
                config.read_messages(item, found);
                has_any = true;
            }
            Some(PLATFORM) => config.read_platform(name, item, found),
            // That is told once for all of it.
            _ if name == NOTIFY => {}
            Some(other) => {
                let what = format!("your home does nothing with `{other}` in `{name}` yet");
                found.note(&item.place, what);
            }
            None => {
                let what = format!("your home does nothing with this in `{name}` yet");
                found.note(&item.place, what);
            }
        }
    }
    if name == NOTIFY && !has_any {
        for node in section.nodes.iter().take(1) {
            found.note(&node.place, elsewhere(NOTIFY).unwrap_or_default());
        }
    }
    config.finish(others, found);
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Vec<String>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let config = Groups::read(&mut reading, &HomeSettings::default());
        let ids = config.map(|config| config.ids()).unwrap_or_default();
        Ok((ids, told(reading)))
    }

    #[test]
    fn groups_stand_in_several_sections() -> TestResult {
        let text = "\
group:
  family: {entities: [person.ada]}
group more:
  doors: {entities: [lock.front]}
light:
  - {platform: group, name: Downstairs, entities: [light.hall]}
sensor: {platform: group, type: mean, name: Warm, entities: [sensor.a]}
notify: {platform: group, name: All, services: [{action: ada}]}
";
        let (ids, told) = read(text)?;
        assert_eq!(told, [""; 0]);
        let expected = [
            "group.family",
            "group.doors",
            "light.downstairs",
            "sensor.warm",
        ];
        assert_eq!(ids, expected);
        Ok(())
    }

    #[test]
    fn a_mistake_is_one_of_its_section() -> TestResult {
        let text = "\
group: {family: {entities: [person.ada]}}
light:
  - {platform: group, name: Downstairs, entites: [light.hall]}
switch: {platform: group, name: Plugs, entities: [switch.a]}
";
        let (ids, told) = read(text)?;
        assert_eq!(
            told,
            [
                "line 3: a group of lights needs `entities`",
                "line 3: `entites` is not a field of a group of lights; did you mean `entities`?",
            ]
        );
        assert_eq!(ids, ["group.family", "switch.plugs"]);
        Ok(())
    }

    /// Fifteen lamps in one another, and ten of anything around them.
    #[test]
    fn there_is_an_end_to_groups_in_one_another_through_all_sections() -> TestResult {
        let inner = |number: usize| match number {
            1 => "light.hall".to_owned(),
            2..=16 => format!("light.l_{}", number - 1),
            _ => format!("group.l_{}", number - 1),
        };
        let group = |number: usize| match number {
            1..=15 => {
                let id = inner(number);
                format!("  - {{platform: group, name: L {number}, entities: {id}}}\n")
            }
            _ => format!("  l_{number}: {{entities: {}}}\n", inner(number)),
        };
        let lights: String = (1..=15).map(group).collect();
        let others: String = (16..=25).map(group).collect();
        let (ids, told) = read(&format!("group:\n{others}light:\n{lights}"))?;
        assert_eq!(
            told,
            [
                "line 7: `group.l_21` is the outermost of more than 20 groups in one another; a \
                 home takes 20 at most"
            ]
        );
        assert_eq!(ids.len(), 15);
        Ok(())
    }

    #[test]
    fn what_else_stands_in_these_sections_is_said() -> TestResult {
        let text = "\
light:
  - {platform: hue}
  - {name: x}
cover: []
fan:
notify: [{platform: smtp}]
";
        let (ids, told) = read(text)?;
        assert_eq!(ids, [""; 0]);
        assert_eq!(
            told,
            [
                "line 2: your home does nothing with `hue` in `light` yet",
                "line 3: your home does nothing with this in `light` yet",
                "line 6: what your home writes to the phones stands in a file of its own, \
                 `notifications.yaml`, and not in `notify`",
            ]
        );
        Ok(())
    }
}
