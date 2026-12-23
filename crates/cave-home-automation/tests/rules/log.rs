// SPDX-License-Identifier: Apache-2.0
//! What the log says about a trigger that has no answer. The rule does not
//! start, and whoever looks for the reason finds it. Home Assistant writes the
//! same warnings (`triggers/numeric_state.py` and `components/template/trigger.py`
//! of release 2026.5.2), at every change; here one is enough until the trigger
//! has an answer again, because a template is asked at every change of anything
//! in the home.

use std::cell::RefCell;
use std::fmt::{Debug, Write};
use std::sync::OnceLock;
use std::thread::LocalKey;

use cave_home_automation::automation::{Action, AutomationConfig, Trigger};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::set_global_default;
use tracing::{Event, Metadata, Subscriber};

use crate::forms::read;
use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

thread_local! {
    static LINES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// The log of this thread, for as long as it is there.
///
/// One writer serves all threads from the first test to the last: `tracing`
/// remembers for each place in the program whether anybody listens to it, and
/// a writer that comes or goes on another thread at that moment can make it
/// forget.
struct Log(&'static LocalKey<RefCell<Option<Vec<String>>>>);

impl Log {
    fn new() -> Self {
        static WRITER: OnceLock<bool> = OnceLock::new();
        WRITER.get_or_init(|| set_global_default(Writer).is_ok());
        LINES.set(Some(Vec::new()));
        Self(&LINES)
    }

    /// The lines since the last time.
    fn lines(&self) -> Vec<String> {
        self.0.replace(Some(Vec::new())).unwrap_or_default()
    }
}

impl Drop for Log {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

struct Writer;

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
        LINES.with_borrow_mut(|lines| lines.as_mut().map(|lines| lines.push(line.0)));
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
    assert_one(&log.lines(), "'calm' is not numeric");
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
    assert_one(&log.lines(), "'storm' is not numeric");
    // A sensor that cannot be reached is an answer.
    home.set("sensor.wind", "unavailable")?;
    home.set("sensor.wind", "unknown")?;
    assert_eq!(log.lines(), NOTHING);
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
    assert_one(&log.lines(), "'calm' is not numeric");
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
    assert_one(&log.lines(), "'storm' is not numeric");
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

/// A rule says itself how loud it is when it cannot start once more.
#[tokio::test(start_paused = true)]
async fn how_loud_a_rule_is_that_is_full() -> TestResult {
    let cases = [
        ("mode: single", Some("WARN")),
        ("max_exceeded: silent", None),
        ("max_exceeded: info", Some("INFO")),
        ("max_exceeded: debug", Some("DEBUG")),
        (
            "{ mode: queued, max: 2, max_exceeded: error }",
            Some("ERROR"),
        ),
        ("{ mode: parallel, max: 2 }", Some("WARN")),
    ];
    for (fields, level) in cases {
        let log = Log::new();
        let mut home = Home::with(&[])?;
        let more = fields.trim_matches(['{', '}']).trim().replace(", ", "\n  ");
        let text = format!(
            "- id: a\n  {more}\n  triggers: {{ trigger: event, event_type: go }}\n  actions:\n    \
             - delay: 60\n"
        );
        for rule in read(&text)?.rules {
            home.add(rule.config)?;
        }
        for _ in 0..if fields.contains("max: 2") { 3 } else { 2 } {
            assert_eq!(log.lines(), NOTHING, "{fields}");
            home.send("go", serde_json::json!({}));
        }
        let lines = log.lines();
        assert_eq!(lines.len(), usize::from(level.is_some()), "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|line| line.starts_with(level.unwrap_or_default()))
        );
    }
    Ok(())
}

/// A rule that goes around for ever is told of, long before it is ended.
#[tokio::test(start_paused = true)]
async fn a_rule_that_goes_around_for_ever_is_told_of() -> TestResult {
    let log = Log::new();
    let mut home = Home::with(&["test.end"])?;
    let text = r#"
- id: around
  triggers: { trigger: event, event_type: go }
  actions:
    - repeat:
        while: "{{ true }}"
        sequence: []
    - action: test.end
"#;
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    home.send("go", serde_json::json!({}));
    home.wait(1).await;
    let lines = log.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("5000th time"), "{lines:?}");
    assert!(lines[1].contains("10000 times"), "{lines:?}");
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}
