// SPDX-License-Identifier: Apache-2.0
//! `recorder:`, or `history:`: the home remembers what happens
//! (<https://www.home-assistant.io/integrations/recorder/>, `CONFIG_SCHEMA` in
//! `components/recorder/__init__.py` of Home Assistant; which release that is
//! stands in the `parity.manifest.toml` of cave-home-history).
//!
//! It begins when one of the two sections is there, and never by itself: nobody
//! is to find out later that it was all written down. Where people are is never
//! kept, whatever stands in the section, and neither is a passage at a door that
//! knows who opens it, nor a password: the recorder sees to that. Which texts are
//! passwords is known here before they say so.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use crate::memory::Memory;
use cave_home_configuration::{Block, Expected, Node};
use cave_home_history::recorder::{Choice, Recorder, RecorderSettings, is_private};
use cave_home_history::store::{FOLDER_NAME, Zone};
use std::time::Duration;

pub struct History;

/// The recorder, and where the page asks it.
pub struct Remembers {
    recorder: Recorder,
    memory: Memory,
}

/// What happens at a door that knows who opens it: somebody was let in.
const PASSAGE: &str = "access_granted";

/// What the recorder of Home Assistant has for its database.
const UNUSED: [&str; 8] = [
    "auto_purge",
    "auto_repack",
    "db_integrity_check",
    "db_max_retries",
    "db_retry_wait",
    "db_url",
    "purge_interval",
    "use_include_order",
];

impl Adapter for History {
    const NAME: &'static str = "the history of your home";
    const COMPONENT: Component = Component::Core;
    type Settings = RecorderSettings;
    type Running = Remembers;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<RecorderSettings> {
        let sections = ["recorder", "history"].map(|name| reading.section(name, settings));
        let mut settings = sections.into_iter().flatten().reduce(both)?;
        settings.history.zone = zone_of(home);
        settings.private_events.insert(PASSAGE.to_owned());
        let passwords = super::helpers::passwords(reading);
        settings.exclude.entity_ids.extend(passwords);
        Some(settings)
    }

    async fn start(settings: &RecorderSettings, with: &With) -> Result<Remembers, NotNow> {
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
        with.memory.is_now(Some(recorder.history()));
        Ok(Remembers {
            recorder,
            memory: with.memory.clone(),
        })
    }

    async fn stop(Remembers { recorder, memory }: Remembers) {
        memory.is_now(None);
        if let Err(error) = recorder.stop().await {
            log_line(&error.to_string());
        }
    }
}

/// The time zone the home goes by, that of the computer unless somebody has
/// written another one.
fn zone_of(home: &HomeSettings) -> Zone {
    let zone = home.clock().zone().and_then(Zone::named);
    zone.unwrap_or_else(Zone::utc)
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
    let list = |name, what| {
        let list = block.field(name)?.value.block(what, section.found)?;
        let chosen = choice(&list, section);
        if name == "include" {
            say_what_is_private(&list, section);
        } else {
            list.unused(&["event_types"]);
        }
        list.finish();
        Some(chosen)
    };
    settings.include = list("include", "what your home remembers").unwrap_or_default();
    settings.exclude = list("exclude", "what your home does not remember").unwrap_or_default();
    block.unused(&UNUSED);
    block.finish();
    Some(settings)
}

fn choice(list: &Block<'_>, section: &Section<'_>) -> Choice {
    let words = |name: &'static str, needs: &'static str, is_right: fn(&str) -> bool| {
        let field = list.field(name);
        let items = field.into_iter().flat_map(|field| field.value.items());
        let word = |node: &Node| {
            let word = node.to_text().unwrap_or_default().trim().to_owned();
            is_right(&word).then_some(word).ok_or(Expected::Said(needs))
        };
        let words = items.filter_map(|node| section.found.value(name, node, word));
        words.collect::<Vec<_>>()
    };
    let kinds = words("domains", "kinds of devices such as `camera`", |word| {
        !word.is_empty() && !word.contains('.')
    });
    let entity_ids = words("entities", "names such as `sensor.garden`", |word| {
        word.contains('.')
    });
    let patterns = "patterns such as `sensor.*_battery`";
    Choice {
        entity_ids: entity_ids.into_iter().collect(),
        kinds: kinds.into_iter().collect(),
        globs: words("entity_globs", patterns, |word| !word.is_empty()),
    }
}

/// Nobody is to wait for something that never comes.
fn say_what_is_private(include: &Block<'_>, section: &Section<'_>) {
    for name in ["domains", "entities"] {
        let items = include
            .field(name)
            .into_iter()
            .flat_map(|field| field.value.items());
        for node in items {
            let word = node.to_text().unwrap_or_default().trim();
            if is_private(word) {
                let what = format!("`{word}` is never written down, whatever stands here");
                section.found.note(&node.place, what);
            }
        }
    }
}

/// What two sections say together.
fn both(mut one: RecorderSettings, mut other: RecorderSettings) -> RecorderSettings {
    for (one, other) in [
        (&mut one.include, &mut other.include),
        (&mut one.exclude, &mut other.exclude),
    ] {
        one.entity_ids.append(&mut other.entity_ids);
        one.kinds.append(&mut other.kinds);
        one.globs.append(&mut other.globs);
    }
    one
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use crate::memory::NoPage;
    use cave_home_history::store::Span;
    use cave_home_hub::{Attributes, Home, HomeConfig, NewEntity};
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::time::Instant;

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
            usual.private_events = words(&["access_granted"]);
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

    /// The state of such a text is the password itself.
    #[test]
    fn a_password_is_not_written_down() -> TestResult {
        let text = "recorder: {exclude: {entities: [sensor.attic]}}\n\
                    input_text: {code: {mode: password}, note: {}}\n";
        let settings = History::read(&mut home_with(text)?, &HomeSettings::default());
        assert_eq!(
            settings.ok_or("it does not remember")?.exclude.entity_ids,
            words(&["input_text.code", "sensor.attic"])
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

    /// From its start to its stop the page can ask it.
    #[tokio::test]
    async fn the_page_can_ask_while_it_runs() -> TestResult {
        let folder =
            std::env::temp_dir().join(format!("cave-home-remembers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let data_dir = folder.clone();
        let with = With {
            home: Home::start(HomeConfig { data_dir })?,
            folder: folder.clone(),
            devices: None,
            address: String::new(),
            hiding: Arc::default(),
            orders: crate::orders::Orders::default(),
            memory: Memory::default(),
            deliveries: cave_home_portal_server::Deliveries::default(),
            cameras: crate::adapters::Cameras::default(),
            at_home: crate::adapters::AtHome::default(),
        };
        let lamp = with.home.add_entity(
            NewEntity {
                platform: "test".to_owned(),
                unique_id: "hall".to_owned(),
                domain: "light".to_owned(),
                name: "Hall".to_owned(),
                device: None,
            },
            None,
        )?;
        with.home.report(&lamp, "on", Attributes::new())?;
        let (settings, _) = read("recorder: {commit_interval: 1}\n")?;
        let mut settings = settings.ok_or("it does not remember")?;
        settings.history.keep_free = 0;
        let ask = || with.memory.page(&lamp, Span::Day, i64::MAX / 2);
        assert_eq!(ask().await, Err(NoPage::NotRemembered));
        let running = History::start(&settings, &with).await;
        let running = running.map_err(|why| format!("{why:?}"))?;
        // It writes once a second.
        let begun = Instant::now();
        while ask().await.is_err() {
            assert!(
                begun.elapsed() < Duration::from_secs(60),
                "nothing is there"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        History::stop(running).await;
        assert_eq!(ask().await, Err(NoPage::NotRemembered));
        with.home.stop().await?;
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }
}
