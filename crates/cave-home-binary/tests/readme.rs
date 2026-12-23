// SPDX-License-Identifier: Apache-2.0
//! What the README tells a person to write and to type.

mod scratch;

use cave_home_binary::automations::{COPY_NAME, FILE_NAME, follow};
use cave_home_binary::cli::{Command as Typed, parse};
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity,
};
use scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Upper bound for the time a lamp waits for its command.
const WAIT: Duration = Duration::from_secs(60);

/// A file of the repository.
fn file(path: &str) -> std::io::Result<String> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::read_to_string(repository.join(path))
}

/// A lamp that notes what it is asked for.
struct Lamp(Sender<Command>);

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let noted = self.0.send(command);
        Box::pin(async move { noted.map_err(|_| ControlError::NotSupported) })
    }
}

/// Something of `domain` that is called `name`.
fn entity(domain: &str, name: &str) -> NewEntity {
    NewEntity {
        platform: "test".to_owned(),
        unique_id: name.to_owned(),
        domain: domain.to_owned(),
        name: name.to_owned(),
        device: None,
    }
}

#[test]
fn the_first_rule_of_the_readme_switches_a_lamp() -> TestResult {
    let readme = file("README.md")?;
    let (_, rest) = readme.split_once("```yaml\n").ok_or("no example")?;
    let (example, about) = rest.split_once("```\n").ok_or("the example has no end")?;
    let folder = Scratch::new()?;
    let data_dir = folder.path().to_owned();
    std::fs::write(data_dir.join(FILE_NAME), example)?;
    let home = Home::start(HomeConfig { data_dir })?;
    let (sender, asked) = channel();
    let lamp = home.add_entity(entity("light", "Porch"), Some(Arc::new(Lamp(sender))))?;
    let switch = home.add_entity(entity("switch", "Door"), None)?;

    // Nothing to correct, nothing without an effect, nothing the home lacks.
    let mut said = Vec::new();
    follow(&home, folder.path(), |line| said.push(line.to_owned()));
    assert_eq!(said.len(), 1, "{said:#?}");
    assert!(said[0].contains("follows 1 rule from"), "{said:#?}");

    // The switch and the lamp come back after a power cut, both on. That is
    // nobody at the door.
    let report = |id: &str, state: &str| home.report(id, state, Attributes::new());
    report(&lamp, "on")?;
    report(&switch, "on")?;
    // Somebody is.
    report(&switch, "off")?;
    report(&switch, "on")?;
    assert_eq!(asked.recv_timeout(WAIT)?, Command::TurnOff);
    assert!(asked.try_recv().is_err());

    // The README names the files as they are called.
    for name in [FILE_NAME, COPY_NAME, cave_home_hub::FILE_NAME] {
        assert!(readme.contains(&format!("`{name}`")), "{name}");
    }
    // What is not possible yet is in the list it links to.
    let list = "crates/cave-home-automation/parity.manifest.toml";
    assert!(about.contains(&format!("]({list})")), "no link");
    assert!(file(list)?.contains("automations.yaml"), "{list}");
    Ok(())
}

/// What stands behind `cargo run --bin cave-home --` in the README, in a block
/// or in a sentence.
#[test]
fn the_commands_of_the_readme_are_commands_of_the_program() -> TestResult {
    let readme = file("README.md")?;
    let mut typed = Vec::new();
    for text in readme.split("cargo run --bin cave-home -- ").skip(1) {
        let text = text.split(['`', '\n']).next().unwrap_or_default();
        let words: Vec<String> = text
            .split_whitespace()
            .map(|word| word.trim_matches('"').to_owned())
            .collect();
        typed.push(parse(&words).map_err(|error| format!("`{text}`: {error}"))?);
    }
    let is_there = |command: fn(&Typed) -> bool| typed.iter().any(command);
    assert!(is_there(|typed| matches!(typed, Typed::Run { .. })));
    assert!(is_there(|typed| matches!(
        typed,
        Typed::CheckAutomations { .. }
    )));
    Ok(())
}
