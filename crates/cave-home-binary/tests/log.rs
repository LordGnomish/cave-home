// SPDX-License-Identifier: Apache-2.0
//! What the parts of the home say about what does not go as it should, and
//! what of that is in the log of the home.
//!
//! The home core here is the real one, with rules from a file. Nothing in the
//! program itself can start a rule as long as no device is connected to it, so
//! the button and the sensor belong to the tests.

mod scratch;

use cave_home_binary::automations::{FILE_NAME, follow};
use cave_home_binary::config::LogLevel;
use cave_home_binary::log::from_parts;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, Home, HomeConfig, NewEntity,
};
use scratch::Scratch;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use tracing::subscriber::{set_global_default, with_default};

type TestError = Box<dyn std::error::Error>;
type TestResult = Result<(), TestError>;

/// Upper bound for a line that comes from the thread of the home.
const WAIT: Duration = Duration::from_secs(60);

/// The button switches the light when it is dark enough, and once more some
/// time later.
const DARK: &str = r#"
- alias: "Light on the stairs"
  triggers:
    - trigger: state
      entity_id: binary_sensor.button
      to: "on"
  conditions:
    - condition: numeric_state
      entity_id: sensor.daylight
      below: 20
  actions:
    - action: light.toggle
      target:
        entity_id: light.stairs
    - delay:
        hours: 1
    - action: light.toggle
      target:
        entity_id: light.stairs
"#;

/// A lamp that does what it is asked for, or cannot be reached.
#[derive(Clone, Copy)]
enum Lamp {
    Works,
    Unplugged,
}

impl Control for Lamp {
    fn command(&self, _: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let answer = match self {
            Self::Works => Ok(()),
            Self::Unplugged => Err(ControlError::Unreachable("nobody answers".to_owned())),
        };
        Box::pin(async move { answer })
    }
}

/// A home that follows [`DARK`], with a lamp, a button and a sensor.
struct House {
    home: Home,
    _folder: Scratch,
}

impl House {
    fn with(lamp: Lamp) -> Result<Self, TestError> {
        let folder = Scratch::new()?;
        let data_dir = folder.path().to_owned();
        std::fs::write(data_dir.join(FILE_NAME), DARK)?;
        let home = Home::start(HomeConfig { data_dir })?;
        let entity = |domain: &str, name: &str| NewEntity {
            platform: "test".to_owned(),
            unique_id: name.to_owned(),
            domain: domain.to_owned(),
            name: name.to_owned(),
            device: None,
        };
        home.add_entity(entity("light", "Stairs"), Some(Arc::new(lamp)))?;
        home.add_entity(entity("binary_sensor", "Button"), None)?;
        home.add_entity(entity("sensor", "Daylight"), None)?;
        let mut said = Vec::new();
        follow(&home, folder.path(), |line| said.push(line.to_owned()));
        assert_eq!(said.len(), 1, "{said:#?}");
        Ok(Self {
            home,
            _folder: folder,
        })
    }

    fn report(&self, entity_id: &str, state: &str) -> TestResult {
        Ok(self.home.report(entity_id, state, Attributes::new())?)
    }

    fn press_the_button(&self) -> TestResult {
        self.report("binary_sensor.button", "off")?;
        self.report("binary_sensor.button", "on")
    }
}

/// A log from `level` on, and the lines in it.
fn log(level: LogLevel) -> (impl tracing::Subscriber + Send + Sync, Receiver<String>) {
    let (sender, lines): (Sender<String>, _) = channel();
    let write = move |line: &str| {
        let _ = sender.send(line.to_owned());
    };
    (from_parts(level, write), lines)
}

/// What a home that does `what` has in its log. This is about what is said on
/// the thread that does it.
fn said(
    level: LogLevel,
    what: impl FnOnce() -> Result<(), TestError>,
) -> Result<Vec<String>, TestError> {
    let (log, lines) = log(level);
    with_default(log, what)?;
    Ok(lines.try_iter().collect())
}

#[test]
fn a_condition_without_an_answer_is_one_line_from_the_level_of_warnings_on() -> TestResult {
    let house = House::with(Lamp::Works)?;
    house.report("sensor.daylight", "bright")?;
    let press = || {
        house.press_the_button()?;
        house.press_the_button()?;
        house.press_the_button()
    };
    let expected = "a condition has no answer and counts as not met — look at how it is written \
                    (error: condition error: \
                    the state of sensor.daylight is not numeric)";
    for level in [
        LogLevel::Warn,
        LogLevel::Info,
        LogLevel::Debug,
        LogLevel::Trace,
    ] {
        assert_eq!(said(level, press)?, [expected], "{level:?}");
    }
    assert_eq!(said(LogLevel::Error, press)?, [""; 0]);
    Ok(())
}

#[test]
fn what_a_sensor_says_stays_in_its_line() -> TestResult {
    let house = House::with(Lamp::Works)?;
    // Two lines, and what a terminal takes for a command.
    let word = "very\r\nbright\u{1b}[2J";
    house.report("sensor.daylight", word)?;
    let lines = said(LogLevel::Warn, || house.press_the_button())?;
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(
        !lines[0].contains("bright"),
        "a rule leaves it out: {lines:#?}"
    );
    // Another part of the home may repeat it.
    let lines = said(LogLevel::Warn, || {
        tracing::warn!(target: "cave_home_hub", state = word, "a sensor says");
        Ok(())
    })?;
    assert_eq!(lines, ["a sensor says (state: very  bright [2J)"]);
    Ok(())
}

#[test]
fn a_rule_that_still_runs_is_said_once() -> TestResult {
    let house = House::with(Lamp::Works)?;
    house.report("sensor.daylight", "7")?;
    let expected = "the automation is still running and is not started again (automation: Light \
                    on the stairs)";
    let press = || {
        house.press_the_button()?;
        house.press_the_button()?;
        house.press_the_button()
    };
    assert_eq!(said(LogLevel::Warn, press)?, [expected]);
    Ok(())
}

/// The steps of a rule run on the thread of the home, so this log is that of
/// the whole process. It may have a line from the home of another test here,
/// which ends in the middle of a rule.
#[test]
fn a_rule_that_fails_is_a_line_at_every_level() -> TestResult {
    let (log, lines) = log(LogLevel::Error);
    set_global_default(log)?;
    let house = House::with(Lamp::Unplugged)?;
    house.report("sensor.daylight", "7")?;
    house.press_the_button()?;
    let expected = "a step of the automation has failed, and what comes after it is left out — \
                    look at \
                    that step (automation: Light on the stairs, error: \
                    light.stairs: the device cannot be reached: nobody answers)";
    let mut said = Vec::new();
    while !said.iter().any(|line| line == expected) {
        let line = lines.recv_timeout(WAIT);
        said.push(line.map_err(|_| format!("there was only {said:#?}"))?);
    }
    Ok(())
}
