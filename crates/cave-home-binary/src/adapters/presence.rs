// SPDX-License-Identifier: Apache-2.0
//! `zone:`, `person:` and `sun:`: where the home is, where the sun stands, and who
//! is there (<https://www.home-assistant.io/integrations/zone/>,
//! <https://www.home-assistant.io/integrations/person/>, and `CONFIG_SCHEMA` in
//! `components/person/__init__.py` of Home Assistant 2026.5.2).
//!
//! A home that knows its place has the sun and `zone.home` without a section.
//!
//! Nobody is followed because somebody else has written their name down:
//! `followed: true` is for each person to agree to, and only this home has it.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_automation::rules::zones_from_text;
use cave_home_configuration::{Expected, Node};
use cave_home_core::util::slugify;
use cave_home_presence::{Person, Presence, PresenceConfig, Zone};
use std::collections::BTreeSet;
use std::future::{Future, ready};

pub struct WhoIsThere;

impl Adapter for WhoIsThere {
    const NAME: &'static str = "the sun, the zones and the people of your home";
    const COMPONENT: Component = Component::Core;
    type Settings = PresenceConfig;
    type Running = Presence;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<PresenceConfig> {
        let zones = reading.section("zone", zones).unwrap_or_default();
        let people = reading.section("person", |section| Some(people(section)));
        let people = people.unwrap_or_default();
        let sun = reading.section("sun", |_| Some(()));
        if home.place.is_none() && zones.is_empty() && people.is_empty() && sun.is_none() {
            return None;
        }
        let usual = PresenceConfig::default();
        Some(PresenceConfig {
            place: home.place,
            radius: home.radius.unwrap_or(usual.radius),
            zones,
            people,
            ..usual
        })
    }

    fn start(
        settings: &PresenceConfig,
        with: &With,
    ) -> impl Future<Output = Result<Presence, NotNow>> + Send {
        let started = Presence::start(settings.clone(), with.home.clone());
        ready(started.map_err(|error| NotNow::Never(error.to_string())))
    }

    async fn stop(presence: Presence) {
        presence.stop().await;
    }
}

fn zones(section: &Section<'_>) -> Option<Vec<Zone>> {
    let text = section.text()?;
    let file = match zones_from_text(text.as_str()) {
        Ok(file) => file,
        Err(problems) => {
            for problem in problems {
                let what = text.hide(&problem.kind.to_string());
                section.found.problem(text.place(problem.line), what);
            }
            return None;
        }
    };
    for note in &file.notes {
        for line in &note.lines {
            let what = format!("`{}` of {} has no effect here", note.field, note.part);
            section.found.note(text.place(*line), what);
        }
    }
    let zones = file.zones.into_iter().map(|zone| Zone {
        name: zone.name,
        circle: zone.circle,
        is_passive: zone.is_passive,
    });
    Some(zones.collect())
}

fn people(section: &Section<'_>) -> Vec<Person> {
    let mut ids = BTreeSet::new();
    let mut people = Vec::new();
    for node in section.items() {
        let Some(block) = node.block("a person", section.found) else {
            continue;
        };
        // The id in the home comes from the name, as in Home Assistant, because
        // rules have that. The other one is for its database.
        let person = block.needed("name", |node| {
            let name = node.to_text()?.trim();
            let id = slugify(name);
            let expected = Expected::Said("a name with a letter or a digit in it");
            (!id.is_empty())
                .then(|| (id, name.to_owned()))
                .ok_or(expected)
        });
        let _ = block.take("id", |node| node.to_text().map(drop));
        let devices = block.field("device_trackers");
        let devices = devices.into_iter().flat_map(|field| field.value.items());
        let devices = devices.filter_map(|node| {
            let read = |node: &Node| {
                let id = node.to_text().unwrap_or_default().trim().to_owned();
                let expected = Expected::Said("names such as `device_tracker.phone`");
                id.starts_with("device_tracker.")
                    .then_some(id)
                    .ok_or(expected)
            };
            section.found.value("device_trackers", node, read)
        });
        let devices: Vec<String> = devices.collect();
        let followed = block.take("followed", Node::to_bool);
        let has_no_word = block.field("followed").is_none();
        block.unused(&["picture", "user_id"]);
        let place = block.place().clone();
        block.finish();
        let Some((id, name)) = person else { continue };
        if !ids.insert(id.clone()) {
            let what = format!("there is somebody with the name `{name}` above already");
            section.found.problem(&place, what);
            continue;
        }
        if has_no_word {
            let what = format!(
                "your home does not follow {name}: whoever agrees to that has `followed: true` here"
            );
            section.found.note(&place, what);
        }
        people.push(Person {
            id,
            name,
            devices,
            is_followed: followed.unwrap_or_default(),
        });
    }
    people
}
