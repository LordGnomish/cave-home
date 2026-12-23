// SPDX-License-Identifier: Apache-2.0
//! `recorder:`, or `history:`: the home remembers what happens
//! (<https://www.home-assistant.io/integrations/recorder/>, `CONFIG_SCHEMA` in
//! `components/recorder/__init__.py` of Home Assistant 2026.5.2).
//!
//! It begins when one of the two sections is there, and never by itself: nobody
//! is to find out later that it was all written down. Where people are is never
//! kept, whatever stands in the section.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Node};
use cave_home_history::recorder::{Choice, Recorder, RecorderSettings};
use cave_home_history::store::FOLDER_NAME;
use std::time::Duration;

pub struct History;

/// The kinds of entities that say where somebody is. The state of a zone is how
/// many people are in it, and with one person that is the same.
const PEOPLE: [&str; 3] = ["person", "device_tracker", "zone"];

/// What the recorder of Home Assistant has for its database.
const UNUSED: [&str; 9] = [
    "auto_purge",
    "auto_repack",
    "db_integrity_check",
    "db_max_retries",
    "db_retry_wait",
    "db_url",
    "include",
    "purge_interval",
    "use_include_order",
];

impl Adapter for History {
    const NAME: &'static str = "the history of your home";
    const COMPONENT: Component = Component::Core;
    type Settings = RecorderSettings;
    type Running = Recorder;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<RecorderSettings> {
        let sections = ["recorder", "history"].map(|name| reading.section(name, settings));
        let mut settings = sections.into_iter().flatten().reduce(both)?;
        let people = PEOPLE.map(str::to_owned);
        settings.exclude.kinds.extend(people);
        Some(settings)
    }

    async fn start(settings: &RecorderSettings, with: &With) -> Result<Recorder, NotNow> {
        let (home, folder, settings) = (with.home.clone(), with.folder.clone(), settings.clone());
        // It reads and writes files before it returns.
        let started =
            tokio::task::spawn_blocking(move || Recorder::start(&home, &folder, settings));
        let started = started
            .await
            .map_err(|error| NotNow::Never(error.to_string()))?;
        let recorder = started.map_err(|error| NotNow::Later(Some(error.to_string())))?;
        log_line(&format!(
            "your home remembers what happens, in {}",
            with.folder.join(FOLDER_NAME).display()
        ));
        Ok(recorder)
    }

    async fn stop(recorder: Recorder) {
        if let Err(error) = recorder.stop().await {
            log_line(&error.to_string());
        }
    }
}

fn settings(section: &Section<'_>) -> Option<RecorderSettings> {
    let block = section
        .one()?
        .block("what your home remembers", section.found)?;
    let mut settings = RecorderSettings::default();
    let days = block.take("purge_keep_days", |node| node.to_whole(1..=3650));
    if let Some(days) = days.and_then(|days| u16::try_from(days).ok()) {
        let keep = &mut settings.history.keep;
        keep.detail_days = days;
        keep.five_minutes_days = keep.five_minutes_days.max(days);
        keep.hours_days = keep.hours_days.max(days);
    }
    let seconds = block.take("commit_interval", |node| node.to_whole(1..=3600));
    if let Some(seconds) = seconds.and_then(|seconds| u64::try_from(seconds).ok()) {
        settings.save_every = Duration::from_secs(seconds);
    }
    let exclude = block.field("exclude");
    if let Some(exclude) = exclude.and_then(|field| {
        let what = "what your home does not remember";
        field.value.block(what, section.found)
    }) {
        settings.exclude = leave_out(&exclude, section);
        exclude.unused(&["entity_globs", "event_types"]);
        exclude.finish();
    }
    block.unused(&UNUSED);
    block.finish();
    Some(settings)
}

fn leave_out(exclude: &Block<'_>, section: &Section<'_>) -> Choice {
    let words = |name: &'static str, needs: &'static str, is_right: fn(&str) -> bool| {
        let field = exclude.field(name);
        let items = field.into_iter().flat_map(|field| field.value.items());
        let word = |node: &Node| {
            let word = node.to_text().unwrap_or_default().trim().to_owned();
            is_right(&word).then_some(word).ok_or(Expected::Said(needs))
        };
        items
            .filter_map(|node| section.found.value(name, node, word))
            .collect()
    };
    Choice {
        entity_ids: words("entities", "names such as `sensor.garden`", |word| {
            word.contains('.')
        }),
        kinds: words("domains", "kinds of devices such as `camera`", |word| {
            !word.is_empty() && !word.contains('.')
        }),
        globs: Vec::new(),
    }
}

/// What two sections say together. `history` of Home Assistant only leaves
/// something out.
fn both(mut one: RecorderSettings, mut other: RecorderSettings) -> RecorderSettings {
    one.exclude.entity_ids.append(&mut other.exclude.entity_ids);
    one.exclude.kinds.append(&mut other.exclude.kinds);
    one
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use std::collections::BTreeSet;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<RecorderSettings>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = History::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    fn words(words: &[&str]) -> BTreeSet<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn a_home_remembers_only_if_somebody_wants_it() -> TestResult {
        assert_eq!(read("sun:\n")?.0, None);
        for wanted in ["recorder:\n", "history:\n", "history: {}\nrecorder:\n"] {
            let (settings, told) = read(wanted)?;
            let mut usual = RecorderSettings::default();
            usual.history.zone = zone_of(&HomeSettings::default());
            assert_eq!(settings, Some(usual));
            assert_eq!(told, [""; 0]);
        }
        Ok(())
    }

    #[test]
    fn its_days_are_those_of_the_home() -> TestResult {
        let mut reading = home_with("recorder:\n")?;
        let home = HomeSettings {
            time_zone: Some("Asia/Kolkata".to_owned()),
            ..HomeSettings::default()
        };
        let settings = History::read(&mut reading, &home).ok_or("it does not remember")?;
        assert_eq!(Some(settings.history.zone), Zone::named("Asia/Kolkata"));
        Ok(())
    }

    #[test]
    fn how_long_how_often_and_what_stands_in_the_section() -> TestResult {
        let text = "\
recorder:
  purge_keep_days: 90
  commit_interval: 30
  include:
    domains: [light, sensor]
    entities: camera.door
    entity_globs: [binary_sensor.*_door, '*.garage']
  exclude:
    domains: camera
    entities: [sensor.garden, sensor.attic]
    entity_globs: sensor.x*
history: {include: {domains: cover}, exclude: {entities: sensor.cellar, entity_globs: '*_y'}}
";
        let (settings, told) = read(text)?;
        let settings = settings.ok_or("it does not remember")?;
        let keep = settings.history.keep;
        assert_eq!(
            (keep.detail_days, keep.five_minutes_days, keep.hours_days),
            (90, 90, 3_653)
        );
        assert_eq!(settings.save_every, Duration::from_secs(30));
        let include = Choice {
            entity_ids: words(&["camera.door"]),
            kinds: words(&["cover", "light", "sensor"]),
            globs: ["binary_sensor.*_door", "*.garage"]
                .map(str::to_owned)
                .into(),
        };
        assert_eq!(settings.include, include);
        let exclude = Choice {
            entity_ids: words(&["sensor.attic", "sensor.cellar", "sensor.garden"]),
            kinds: words(&["camera"]),
            globs: ["sensor.x*", "*_y"].map(str::to_owned).into(),
        };
        assert_eq!(settings.exclude, exclude);
        assert_eq!(told, [""; 0]);
        Ok(())
    }

    #[test]
    fn whoever_wants_to_remember_where_people_are_is_told() -> TestResult {
        let text = "recorder: {include: {domains: [person, light], entities: zone.home}}\n";
        let (settings, told) = read(text)?;
        assert!(settings.is_some());
        assert_eq!(
            told,
            ["person", "zone.home"].map(|name| format!(
                "line 1: `{name}` is never written down, whatever stands here"
            ))
        );
        Ok(())
    }

    #[test]
    fn a_mistake_is_told_and_nothing_is_written_down() -> TestResult {
        let text = "recorder: {purge_keep_days: 0, include: {entity_globs: ''}, \
                    exclude: {domains: [a.b], entities: camera}}\n";
        let (settings, told) = read(text)?;
        assert_eq!(settings, None);
        assert_eq!(
            told,
            [
                "line 1: `purge_keep_days` needs a whole number from 1 to 3650, not `0`",
                "line 1: `entity_globs` needs patterns such as `sensor.*_battery`, not ``",
                "line 1: `domains` needs kinds of devices such as `camera`, not `a.b`",
                "line 1: `entities` needs names such as `sensor.garden`, not `camera`",
            ]
        );
        Ok(())
    }
}
