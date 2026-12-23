// SPDX-License-Identifier: Apache-2.0
//! What the log says about a trigger that has no answer. The rule does not
//! start, and whoever looks for the reason finds it. Home Assistant writes the
//! same warnings (`triggers/numeric_state.py` and `components/template/trigger.py`
//! of release 2026.5.2), at every change; here one is enough until the trigger
//! has an answer again, because a template is asked at every change of anything
//! in the home.

use std::fmt::{Debug, Write};
use std::sync::{Arc, Mutex, PoisonError};

use cave_home_automation::automation::{Action, AutomationConfig, Trigger};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::{DefaultGuard, set_default};
use tracing::{Event, Metadata, Subscriber};

use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

/// The log of this thread, for as long as it is there.
struct Log {
    lines: Arc<Mutex<Vec<String>>>,
    _held: DefaultGuard,
}

impl Log {
    fn new() -> Self {
        let lines = Arc::default();
        Self {
            lines: Arc::clone(&lines),
            _held: set_default(Writer(lines)),
        }
    }

    /// The lines since the last time.
    fn lines(&self) -> Vec<String> {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *lines)
    }
}

struct Writer(Arc<Mutex<Vec<String>>>);

/// `WARN message field=value`
struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        let _ = match field.name() {
            "message" => write!(self.0, " {value:?}"),
            name => write!(self.0, " {name}={value:?}"),
        };
    }
}

impl Subscriber for Writer {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("cave_home_automation")
    }

    fn event(&self, event: &Event<'_>) {
        let mut line = Line(event.metadata().level().to_string());
        event.record(&mut line);
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lines.push(line.0);
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}
    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
    fn enter(&self, _span: &Id) {}
    fn exit(&self, _span: &Id) {}
}

fn above_five(entity_id: &str) -> Trigger {
    Trigger::NumericState {
        entity_id: entity_id.into(),
        above: Some(5.0),
        below: None,
    }
}

fn windy() -> Trigger {
    Trigger::Template {
        value_template: "{{ states('sensor.wind') | int > 5 }}".into(),
    }
}

/// The rule `awning` with `trigger`.
fn awning(trigger: Trigger) -> AutomationConfig {
    rule("awning", vec![trigger], vec![], vec![call("awning", "in")])
}

/// One warning, with the rule and what is wrong in it.
#[track_caller]
fn assert_one(lines: &[String], reason: &str) {
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert!(line.starts_with("WARN a trigger has no answer"), "{line}");
    assert!(line.contains("automation=awning "), "{line}");
    assert!(line.contains(reason), "{line}");
}

#[tokio::test]
async fn a_word_where_a_number_belongs() -> TestResult {
    let log = Log::new();
    let mut home = Home::with(&["awning.in"])?;
    home.set("sensor.wind", "calm")?;
    home.add(awning(above_five("sensor.wind")))?;
    assert_one(&log.lines(), "the state of sensor.wind is not numeric");
    for state in ["breeze", "calm", "breeze"] {
        home.set("sensor.wind", state)?;
    }
    assert_eq!(log.lines(), NOTHING, "it is said already");
    // It has an answer, and then none again.
    home.set("sensor.wind", "3")?;
    home.set("sensor.wind", "12")?;
    assert_eq!(home.called().await, ["awning.in"]);
    assert_eq!(log.lines(), NOTHING);
    home.set("sensor.wind", "storm")?;
    home.set("sensor.wind", "calm")?;
    assert_one(&log.lines(), "the state of sensor.wind is not numeric");
    // A sensor that cannot be reached is an answer.
    home.set("sensor.wind", "unavailable")?;
    home.set("sensor.wind", "unknown")?;
    assert_eq!(log.lines(), NOTHING);
    Ok(())
}

/// What stands in a state is for the home and not for its log: a line names the
/// entity, and not its state.
#[tokio::test]
async fn a_line_does_not_repeat_a_state() -> TestResult {
    let log = Log::new();
    let mut home = Home::with(&["awning.in"])?;
    home.set("sensor.wind", "Gale 41.0256")?;
    home.add(awning(above_five("sensor.wind")))?;
    let mut lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    for template in [
        "{{ states('sensor.wind') | float > 5 }}",
        "{{ states('sensor.wind') | int > 5 }}",
        "{{ states('sensor.wind') | abs > 5 }}",
        "{{ -states('sensor.wind') > 5 }}",
        "{{ states('sensor.wind') | round > 5 }}",
        "{{ states('sensor.wind') * 1.5 > 5 }}",
        "{{ states('sensor.wind') - 1 > 5 }}",
        "{{ states('sensor.wind') < 5 }}",
    ] {
        let value_template = template.to_owned();
        home.add(awning(Trigger::Template { value_template }))?;
        let told = log.lines();
        assert_eq!(told.len(), 1, "{template}: {told:?}");
        lines.extend(told);
    }
    for line in &lines {
        assert!(!line.contains("Gale") && !line.contains("41.02"), "{line}");
    }
    Ok(())
}

/// The template is asked whenever anything changes in the home.
#[tokio::test]
async fn a_template_that_ends_in_an_error() -> TestResult {
    let log = Log::new();
    let mut home = Home::with(&["awning.in"])?;
    home.set("sensor.wind", "unavailable")?;
    home.add(awning(windy()))?;
    assert_one(&log.lines(), "template error");
    for watts in 0..100 {
        home.set("sensor.washing_machine", &watts.to_string())?;
    }
    assert_eq!(log.lines(), NOTHING);
    home.set("sensor.wind", "3")?;
    home.set("sensor.wind", "unavailable")?;
    home.set("sensor.washing_machine", "0")?;
    assert_one(&log.lines(), "template error");
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}

/// A step that waits for the wind.
#[tokio::test]
async fn a_wait_says_it_too() -> TestResult {
    let log = Log::new();
    let mut home = Home::with(&["awning.in"])?;
    home.set("sensor.wind", "calm")?;
    let wait = Action::WaitForTrigger {
        trigger: above_five("sensor.wind"),
        timeout_ms: None,
    };
    let steps = vec![wait, call("awning", "in")];
    home.add(rule(
        "awning",
        vec![becomes_on("switch.awning")],
        vec![],
        steps,
    ))?;
    assert_eq!(log.lines(), NOTHING);
    home.set("switch.awning", "on")?;
    assert_eq!(home.called().await, NOTHING);
    assert_one(&log.lines(), "the state of sensor.wind is not numeric");
    Ok(())
}

/// Nobody looks for the reason why a rule that is turned off does nothing.
#[tokio::test]
async fn a_rule_that_is_turned_off_says_nothing() -> TestResult {
    let log = Log::new();
    let mut home = Home::with(&["awning.in"])?;
    home.set("sensor.wind", "calm")?;
    home.add(AutomationConfig {
        enabled: false,
        ..awning(above_five("sensor.wind"))
    })?;
    home.set("sensor.wind", "breeze")?;
    assert_eq!(log.lines(), NOTHING);
    assert!(home.engine.enable("awning"));
    home.set("sensor.wind", "storm")?;
    assert_one(&log.lines(), "the state of sensor.wind is not numeric");
    Ok(())
}

/// A rule that follows every start is told of its own as well. That is no
/// reason for a warning; to be started while it is at work is one.
#[tokio::test(start_paused = true)]
async fn a_rule_that_hears_of_itself_says_nothing() -> TestResult {
    let log = Log::new();
    let mut home = Home::with(&["log.line"])?;
    let every_start = Trigger::Event {
        event_type: "automation_triggered".into(),
        event_data: None,
    };
    let steps = vec![
        call("log", "line"),
        Action::Delay {
            milliseconds: 60_000,
        },
    ];
    home.add(rule("diary", vec![every_start], vec![], steps))?;
    let bell = vec![becomes_on("binary_sensor.button")];
    home.add(rule("bell", bell, vec![], vec![]))?;
    home.set("binary_sensor.button", "on")?;
    assert_eq!(home.called().await, ["log.line"]);
    assert_eq!(log.lines(), NOTHING);
    home.set("binary_sensor.button", "off")?;
    home.set("binary_sensor.button", "on")?;
    let lines = log.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("still running"), "{lines:?}");
    assert!(lines[0].contains("automation=diary"), "{lines:?}");
    Ok(())
}
