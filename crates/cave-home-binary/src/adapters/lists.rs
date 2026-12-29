// SPDX-License-Identifier: Apache-2.0
//! `todo:`: the lists of the home, what to buy and what to do
//! ([`cave_home_household::home`]).
//!
//! Home Assistant asks for the name of a list in a dialogue
//! (<https://www.home-assistant.io/integrations/local_todo/>), and `name` is all
//! there is here as well. Its own section `todo` lists platforms, which this home
//! does not have.

use super::{Adapter, NotNow, With};
use crate::Component;
use crate::configuration::{HomeSettings, Reading, Section};
use cave_home_configuration::Expected;
use cave_home_core::util::slugify;
use cave_home_household::home::{ListConfig, Lists as Running, ListsConfig};
use std::collections::BTreeSet;

pub struct Lists;

impl Adapter for Lists {
    const NAME: &'static str = "the lists of your home";
    const COMPONENT: Component = Component::Core;
    type Settings = ListsConfig;
    /// `None` in a home without lists.
    type Running = Option<Running>;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<ListsConfig> {
        let read = |section: &Section<'_>| Some(lists(section));
        let lists = reading.section("todo", read);
        let is_in_doubt = reading.is_in_doubt("todo") || reading.has_nearly("todo");
        if lists.is_none() && is_in_doubt {
            return None;
        }
        // A home without them forgets those that it had, and not what is in them.
        let lists = lists.unwrap_or_default();
        Some(ListsConfig { lists })
    }

    async fn start(settings: &ListsConfig, with: &With) -> Result<Option<Running>, NotNow> {
        let started = if settings.lists.is_empty() {
            Running::forget(&with.home).map(|()| None)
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

fn lists(section: &Section<'_>) -> Vec<ListConfig> {
    let mut ids = BTreeSet::new();
    let mut lists = Vec::new();
    for node in section.items() {
        let Some(block) = node.block("a list", section.found) else {
            continue;
        };
        if let Some(field) = block.field("platform") {
            let what = "lists of a platform are not possible yet; a `name` alone is a list that \
                        your home keeps itself";
            section.found.problem(&field.place, what);
            continue;
        }
        // The id in the home comes from the name, as in Home Assistant.
        let name = block.needed("name", |node| {
            let name = node.to_text()?.trim();
            let id = slugify(name);
            match id.len() {
                0 => Err(Expected::Said("a name with a letter or a digit in it")),
                1..=64 => Ok((id, name.to_owned())),
                _ => Err(Expected::Said("a shorter name")),
            }
        });
        let place = block.place().clone();
        block.finish();
        let Some((id, name)) = name else {
            continue;
        };
        if !ids.insert(id.clone()) {
            let what = format!("there is a list with the name `{name}` above already");
            section.found.problem(&place, what);
            continue;
        }
        lists.push(ListConfig { id, name });
    }
    lists
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<ListsConfig>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let settings = Lists::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_list_is_a_name() -> TestResult {
        let (settings, told) = read(
            "todo:\n  - name: Al\u{131}\u{15f}veri\u{15f}\n  - name: Things to do\ntodo of ada:\n  name: Books\n",
        )?;
        assert_eq!(told, [""; 0]);
        let list = |id: &str, name: &str| ListConfig {
            id: id.to_owned(),
            name: name.to_owned(),
        };
        assert_eq!(
            settings.ok_or("none")?.lists,
            [
                list("alisveris", "Al\u{131}\u{15f}veri\u{15f}"),
                list("things_to_do", "Things to do"),
                list("books", "Books"),
            ]
        );
        Ok(())
    }

    /// Whoever has only slipped in the name of the section does not want the home
    /// to forget its lists.
    #[test]
    fn a_home_without_lists_and_a_slip() -> TestResult {
        for text in ["", "todo:\n", "todo: []\n"] {
            let none = Some(ListsConfig::default());
            assert_eq!(read(text)?, (none, Vec::new()), "{text}");
        }
        assert_eq!(read("todos:\n  - {name: Books}\n")?.0, None);
        Ok(())
    }

    #[test]
    fn mistakes_about_lists_are_told() -> TestResult {
        // The home would have none of its lists then, and nobody would say so.
        let long = "Books ".repeat(11);
        let (settings, told) = read(&format!("todo: [{{name: Books}}, {{name: {long}}}]\n"))?;
        assert_eq!(settings, None);
        assert!(told[0].contains("`name` needs a shorter name"), "{told:?}");
        let text = "\
todo:
  - {name: Books}
  - {name: books}
  - {name: \"?!\"}
  - {platform: todoist, name: Jobs}
  - {name: Jobs, file: jobs.json}
  - {}
";
        let (settings, told) = read(text)?;
        assert_eq!(settings, None);
        assert_eq!(
            told,
            [
                "line 3: there is a list with the name `books` above already",
                "line 4: `name` needs a name with a letter or a digit in it, not `?!`",
                "line 5: lists of a platform are not possible yet; a `name` alone is a list \
                 that your home keeps itself",
                "line 6: `file` is not a field of a list",
                "line 7: a list needs `name`",
            ]
        );
        Ok(())
    }
}
