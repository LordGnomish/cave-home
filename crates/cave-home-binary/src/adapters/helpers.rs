// SPDX-License-Identifier: Apache-2.0
//! What a home has besides its devices: switches, numbers and texts that
//! somebody has made up, counters and timers, schedules, scenes and scripts, each
//! in the section it has in Home Assistant 2026.5.2 ([`cave_home_helpers`]).
//!
//! They are always there, also without a section: a rule can make a scene of its
//! own, and what somebody has taken out of the file is to leave the home.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::Node;
use cave_home_helpers::{Config, HelpersError, Problem, Text};

pub struct Helpers;

/// Their sections. Each is read by itself, so that a mistake is one of its own.
const SECTIONS: [&str; 11] = [
    "input_boolean",
    "input_button",
    "input_number",
    "input_select",
    "input_text",
    "input_datetime",
    "counter",
    "timer",
    "schedule",
    "scene",
    "script",
];

impl Adapter for Helpers {
    const NAME: &'static str = "the part with your timers, scenes and scripts";
    const COMPONENT: Component = Component::Core;
    type Settings = Config;
    type Running = cave_home_helpers::Helpers;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Config> {
        let mut all = Config::default();
        for name in SECTIONS {
            match reading.section(name, |section| things(name, section)) {
                Some(config) => all = all.and(config),
                None if reading.is_in_doubt(name) => all.is_not_read(name),
                None => {}
            }
        }
        Some(all)
    }

    async fn start(settings: &Config, with: &With) -> Result<Self::Running, NotNow> {
        let (home, settings) = (with.home.clone(), settings.clone());
        // It reads a file before it returns.
        let started = tokio::task::spawn_blocking(move || Self::Running::start(settings, &home));
        let started = started
            .await
            .map_err(|error| NotNow::Never(error.to_string()))?;
        started.map_err(|error| match error {
            // Somebody can change that while the home runs.
            HelpersError::Unreadable { .. } => NotNow::Later(Some(error.to_string())),
            error => NotNow::Never(error.to_string()),
        })
    }

    fn rules_are_there(running: &Self::Running) {
        if let Err(error) = running.rules_are_there() {
            log_line(&error.to_string());
        }
    }

    async fn stop(running: Self::Running) {
        if let Err(error) = running.stop().await {
            log_line(&error.to_string());
        }
    }
}

/// What is in the section `name`, which can stand there several times with
/// different words behind its name.
fn things(name: &'static str, section: &Section<'_>) -> Option<Config> {
    // Home Assistant makes an empty list of some of them for everybody.
    let nodes = section.nodes.iter().filter(|node| !node.items().is_empty());
    let texts = nodes.map(|node| section.text_of(node));
    // The reader calls each of them by its number.
    let texts: Vec<_> = texts
        .enumerate()
        .map(|(number, text)| (number.to_string(), text))
        .collect();
    let given = texts.iter();
    let given = given.map(|(number, text)| Text::section(name, number, text.as_str()));
    let problems = match Config::read(&given.collect::<Vec<_>>()) {
        Ok(config) => return Some(config),
        Err(problems) => problems,
    };
    let text_of = |file: &str| {
        let found = texts.iter().find(|(number, _)| number == file);
        found.map(|(_, text)| text)
    };
    for problem in problems {
        let Problem {
            file,
            line,
            part,
            what,
            other,
        } = problem;
        let Some(text) = text_of(&file) else { continue };
        let what = part.map_or_else(|| what.clone(), |part| format!("{part}: {what}"));
        let other = other.and_then(|(file, line)| Some(text_of(&file)?.place(line)));
        let other = other.map_or_else(String::new, |place| format!(", in {place}"));
        let what = format!("{what}{other}");
        section.found.problem(text.place(line), text.hide(&what));
    }
    None
}

/// The ids of the texts in the file that are passwords. What such a text is worth
/// is for nobody to read later.
pub fn passwords(reading: &Reading) -> Vec<String> {
    let is_password = |node: &Node| {
        let mode = node.field("mode").and_then(|mode| mode.to_text().ok());
        mode == Some("password")
    };
    let mut ids = Vec::new();
    for node in reading.whatever_counts("input_text") {
        if let cave_home_configuration::Value::Fields(fields) = &node.value {
            let secret = fields.iter().filter(|field| is_password(&field.value));
            ids.extend(secret.map(|field| format!("input_text.{}", field.name)));
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::COPY_NAME;
    use crate::configuration::testing::{home_of, home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(mut reading: Reading) -> (Vec<String>, Vec<String>) {
        let config = Helpers::read(&mut reading, &HomeSettings::default());
        let ids = config.map(|config| config.ids()).unwrap_or_default();
        (ids, told(reading))
    }

    /// One of each kind.
    const EACH: &str = "\
input_boolean: {guests: {}}
input_button: {bell: {}}
input_number: {warm: {min: 5, max: 30}}
input_select: {mood: {options: [calm, loud]}}
input_text: {note: {}}
input_datetime: {tea: {has_time: true}}
counter: {visits: {}}
timer: {bath: {duration: 600}}
schedule: {work: {name: Work, monday: [{from: \"08:00\", to: \"17:00\"}]}}
scene: [{name: Film, entities: {light.hall: \"off\"}}]
script: {evening: {sequence: [{action: scene.turn_on, target: {entity_id: scene.film}}]}}
";

    #[test]
    fn every_section_is_in_the_home() -> TestResult {
        let (ids, told) = read(home_with(EACH)?);
        assert_eq!(told, [""; 0]);
        assert_eq!(
            ids,
            [
                "input_boolean.guests",
                "input_button.bell",
                "input_number.warm",
                "input_select.mood",
                "input_text.note",
                "input_datetime.tea",
                "counter.visits",
                "timer.bath",
                "schedule.work",
                "scene.film",
                "script.evening",
            ]
        );
        Ok(())
    }

    /// Those that Home Assistant makes for everybody are empty at first, and a
    /// section with another name is not one of these with a slip in it.
    #[test]
    fn what_is_empty_is_no_mistake_and_others_are_none_of_these() -> TestResult {
        let empty = "script: []\nscene:\nscene more: []\ninput_text: {}\ntimer:\n";
        assert_eq!(read(home_with(empty)?), (Vec::new(), Vec::new()));
        let mut others = String::new();
        let names = ["cover", "sensor", "switch", "light", "group", "template"];
        for name in names {
            others += &format!("{name}: [{{platform: x}}]\n");
        }
        let (_, told) = read(home_with(&others)?);
        let expected = names.iter().enumerate().map(|(index, name)| {
            let line = index + 1;
            format!("line {line}: your home does nothing with `{name}` yet")
        });
        assert_eq!(told, expected.collect::<Vec<_>>());
        let (_, told) = read(home_with("input_bolean: {a: {}}\n")?);
        assert_eq!(
            told,
            ["line 1: there is no section `input_bolean`; did you mean `input_boolean`?"]
        );
        Ok(())
    }

    /// As in Home Assistant, the scenes and the scripts have files of their own,
    /// and a section can be there again with another word behind its name.
    #[test]
    fn they_can_come_from_several_files() -> TestResult {
        let files = |scripts: &'static str| {
            [
                (
                    "configuration.yaml",
                    "scene: !include scenes.yaml\nscript: !include scripts.yaml\nscript more:\n  \
                     tea: {sequence: []}\ntimer: {bath: {}}\ntimer up: {attic: {}}\n",
                ),
                ("scenes.yaml", "- name: Film\n  entities: {}\n"),
                ("scripts.yaml", scripts),
            ]
        };
        let (ids, told) = read(home_of(&files("evening:\n  sequence: []\n"))?);
        assert_eq!(told, [""; 0]);
        let expected = [
            "timer.bath",
            "timer.attic",
            "scene.film",
            "script.evening",
            "script.tea",
        ];
        assert_eq!(ids, expected);

        let twice = "evening:\n  sequence: []\ntea:\n  sequence: []\n";
        let (ids, told) = read(home_of(&files(twice))?);
        assert_eq!(ids, expected[..3]);
        assert_eq!(
            told,
            [
                "line 4: script \"tea\": there is one with this name already, in scripts.yaml, line 3"
            ]
        );
        Ok(())
    }

    #[test]
    fn a_mistake_is_one_of_its_section_and_the_others_are_there() -> TestResult {
        let text = EACH.replace("duration: 600", "durration: 600");
        let (ids, told) = read(home_with(&text)?);
        assert_eq!(
            told,
            [
                "line 8: timer \"bath\": `durration` is not a setting of a timer; did you mean \
                 `duration`?"
            ]
        );
        assert_eq!(ids.len(), 10);
        assert!(!ids.contains(&"timer.bath".to_owned()));

        // It is as it was before, if it was all right once.
        let before = "timer: {kitchen: {}}\n";
        let files = [("configuration.yaml", text.as_str()), (COPY_NAME, before)];
        let (ids, _) = read(home_of(&files)?);
        assert_eq!(ids.len(), 11);
        assert!(ids.contains(&"timer.kitchen".to_owned()));
        Ok(())
    }

    /// Nothing of a section with a mistake is taken out of the home, and what is
    /// not in the file any more is.
    #[test]
    fn a_section_that_nobody_can_read_is_not_an_empty_one() -> TestResult {
        let unread = |text: &str| -> std::io::Result<Vec<&'static str>> {
            let mut reading = home_with(text)?;
            let names = SECTIONS.into_iter().filter(|name| {
                reading
                    .section(name, |section| things(name, section))
                    .is_none()
                    && reading.is_in_doubt(name)
            });
            Ok(names.collect())
        };
        assert_eq!(unread("timer: {bath: 5}\ncounter: {}\n")?, ["timer"]);
        assert_eq!(unread("timer: {bath: {}}\n")?, [""; 0]);
        assert_eq!(unread("timer: \"\n")?, SECTIONS);
        Ok(())
    }

    #[test]
    fn nothing_secret_is_in_a_message() -> TestResult {
        let files = [
            (
                "configuration.yaml",
                "input_text: {code: {mode: !secret alarm, initial: !secret alarm}}\n",
            ),
            ("secrets.yaml", "alarm: tulip-7-kettle\n"),
        ];
        let (_, told) = read(home_of(&files)?);
        assert!(!told.is_empty());
        assert!(!told.concat().contains("kettle"), "{told:#?}");
        Ok(())
    }

    #[test]
    fn the_passwords_are_known_also_those_from_before() -> TestResult {
        let text = "input_text: {code: {mode: password}, note: {mode: text}, plain: }\n\
                    input_text more: {pin: {mode: \"password\"}}\n";
        assert_eq!(
            passwords(&home_with(text)?),
            ["input_text.code", "input_text.pin"]
        );
        let files = [("configuration.yaml", "input_text: 5\n"), (COPY_NAME, text)];
        assert_eq!(
            passwords(&home_of(&files)?),
            ["input_text.code", "input_text.pin"]
        );
        Ok(())
    }
}
