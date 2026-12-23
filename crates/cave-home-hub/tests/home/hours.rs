// SPDX-License-Identifier: Apache-2.0
//! Rules by the clock and states that last in a running home: from the text
//! of a file to what a device is asked for.
//!
//! The test holds the clock of the home. It also goes on by itself, as fast
//! as a real one, so nothing here depends on a single minute.

use crate::support::{Scratch, TestError, TestResult, entity, has_run, next_step, notes, within};
use cave_home_automation::rules;
use cave_home_hub::{Attributes, Clock, Command, Home, Refused, TestClock, UnknownZone};
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::sync::mpsc::UnboundedReceiver;

const ON: Command = Command::TurnOn { brightness: None };
const OFF: Command = Command::TurnOff;

const MOTION: &str = "binary_sensor.motion";

const fn minutes(count: u64) -> Duration {
    Duration::from_secs(count * 60)
}

const fn hours(count: u64) -> Duration {
    minutes(count * 60)
}

/// A home in `zone`, where it is `start`, that follows the rules in `text`. It
/// has a sensor, `Motion`, and a lamp, `Lamp`, that notes what it is asked for.
fn home_with(
    scratch: &Scratch,
    (start, zone): (OffsetDateTime, &str),
    text: &str,
) -> Result<(Home, TestClock, UnboundedReceiver<Command>), TestError> {
    let hands = TestClock::at(start);
    let clock = hands.clock().in_zone(zone)?;
    let home = Home::prepare(scratch.config())?.with_clock(clock).start();
    let (control, asked) = notes();
    home.add_entity(entity("light", "1", "Lamp"), control)?;
    home.add_entity(entity("binary_sensor", "2", "Motion"), None)?;
    let file = rules::from_text(text).map_err(|problems| format!("{problems:?}"))?;
    for rule in file.rules {
        home.automations().add(rule.config)?;
    }
    Ok((home, hands, asked))
}

/// Somebody passes the sensor and is gone.
fn pass_by(home: &Home) -> Result<(), Refused> {
    home.report(MOTION, "on", Attributes::new())?;
    home.report(MOTION, "off", Attributes::new())
}

const BREAKFAST: &str = r#"
- id: breakfast
  triggers:
    - trigger: time
      at: "07:00"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.lamp
"#;

#[tokio::test]
async fn a_lamp_goes_on_at_seven_and_once() -> TestResult {
    let scratch = Scratch::new()?;
    let half_past_six = datetime!(2027-06-01 06:30 +3);
    let (home, hands, mut asked) =
        home_with(&scratch, (half_past_six, "Europe/Istanbul"), BREAKFAST)?;
    hands.pass(minutes(15));
    next_step(&home).await?;
    assert!(asked.try_recv().is_err(), "not at a quarter to seven");
    hands.pass(minutes(30));
    assert_eq!(within(asked.recv()).await?, Some(ON));
    has_run(&home, "breakfast", 1).await?;
    // The rest of the day, and the next morning.
    hands.pass(hours(12));
    next_step(&home).await?;
    has_run(&home, "breakfast", 1).await?;
    hands.pass(hours(12));
    assert_eq!(within(asked.recv()).await?, Some(ON));
    has_run(&home, "breakfast", 2).await?;
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// In the night in which the clocks in Berlin go from two to three nobody sees
/// half past two.
#[tokio::test]
async fn a_time_that_does_not_come_starts_nothing() -> TestResult {
    let text = r"
- id: never on that day
  triggers:
    - trigger: time
      at: 02:30
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
- id: three
  triggers:
    - trigger: time
      at: 03:00
  actions:
    - action: light.turn_off
      target: { entity_id: light.lamp }
";
    let scratch = Scratch::new()?;
    let night = datetime!(2027-03-28 01:30 +1);
    let (home, hands, mut asked) = home_with(&scratch, (night, "Europe/Berlin"), text)?;
    hands.pass(hours(1));
    assert_eq!(within(asked.recv()).await?, Some(OFF));
    has_run(&home, "three", 1).await?;
    has_run(&home, "never on that day", 0).await?;
    // It is 3:30. The next night has every hour again.
    hands.pass(minutes(23 * 60 + 15));
    assert_eq!(within(asked.recv()).await?, Some(ON));
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// The light in the cellar goes off when nobody has been there for a while,
/// but only in the evening and in the night.
#[tokio::test]
async fn a_light_goes_off_when_nobody_was_there_for_a_while() -> TestResult {
    let text = r#"
- id: cellar
  triggers:
    - trigger: state
      entity_id: binary_sensor.motion
      to: "off"
      for: "00:40:00"
  conditions:
    - condition: time
      after: "20:45"
      before: "06:15"
  actions:
    - action: light.turn_off
      target: { entity_id: light.lamp }
"#;
    let scratch = Scratch::new()?;
    let seven = datetime!(2027-06-01 19:00 +3);
    let (home, hands, mut asked) = home_with(&scratch, (seven, "Europe/Istanbul"), text)?;
    pass_by(&home)?;
    // Five to eight is too early in the evening.
    hands.pass(minutes(55));
    next_step(&home).await?;
    has_run(&home, "cellar", 0).await?;

    // At twenty to nine somebody comes, and 25 minutes later somebody else.
    hands.pass(minutes(45));
    pass_by(&home)?;
    hands.pass(minutes(25));
    pass_by(&home)?;
    hands.pass(minutes(25));
    next_step(&home).await?;
    has_run(&home, "cellar", 0).await?;
    hands.pass(minutes(30));
    assert_eq!(within(asked.recv()).await?, Some(OFF));
    has_run(&home, "cellar", 1).await?;

    // The last one comes shortly before midnight.
    hands.pass(minutes(105));
    pass_by(&home)?;
    hands.pass(minutes(60));
    assert_eq!(within(asked.recv()).await?, Some(OFF));
    has_run(&home, "cellar", 2).await?;
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// By a pattern, in a zone that is not whole hours from the others, and only
/// if the sensor has been quiet for some hours.
#[tokio::test]
async fn a_pattern_and_a_condition_that_lasts() -> TestResult {
    let text = r#"
- id: airing
  triggers:
    - trigger: time_pattern
      hours: "/6"
  conditions:
    - condition: state
      entity_id: binary_sensor.motion
      state: "off"
      for: { hours: 3 }
  actions:
    - action: light.turn_on
      target: { entity_id: light.lamp }
"#;
    let scratch = Scratch::new()?;
    let morning = datetime!(2027-06-01 10:00 +5:45);
    let (home, hands, mut asked) = home_with(&scratch, (morning, "Asia/Kathmandu"), text)?;
    pass_by(&home)?;
    hands.pass(minutes(135));
    next_step(&home).await?;
    has_run(&home, "airing", 0).await?;
    hands.pass(hours(6));
    assert_eq!(within(asked.recv()).await?, Some(ON));
    has_run(&home, "airing", 1).await?;
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

const QUIET: &str = r#"
- id: quiet
  triggers:
    - trigger: state
      entity_id: binary_sensor.motion
      to: "off"
      for: { minutes: 40 }
  actions:
    - action: light.turn_off
      target: { entity_id: light.lamp }
"#;

/// A rule that is turned off or removed waits for nothing any more.
#[tokio::test]
async fn a_wait_ends_with_its_rule() -> TestResult {
    let scratch = Scratch::new()?;
    let noon = datetime!(2027-06-01 12:00 +3);
    let text = format!("{QUIET}{BREAKFAST}");
    let (home, hands, mut asked) = home_with(&scratch, (noon, "Europe/Istanbul"), &text)?;
    pass_by(&home)?;
    next_step(&home).await?;
    assert!(home.automations().set_enabled("quiet", false));
    assert!(home.automations().set_enabled("quiet", true));
    hands.pass(hours(2));
    next_step(&home).await?;
    has_run(&home, "quiet", 0).await?;

    pass_by(&home)?;
    next_step(&home).await?;
    assert!(home.automations().remove("quiet"));
    assert!(home.automations().remove("breakfast"));
    hands.pass(hours(24));
    next_step(&home).await?;
    home.stop().await?;
    assert_eq!(within(asked.recv()).await?, None);
    Ok(())
}

/// The stop ends the timer of the clock and whatever waits for something to
/// last, and neither holds anything of the home.
#[tokio::test]
async fn nothing_waits_after_the_stop() -> TestResult {
    let scratch = Scratch::new()?;
    let noon = datetime!(2027-06-01 12:00 +3);
    let text = format!("{QUIET}{BREAKFAST}");
    let (home, hands, mut asked) = home_with(&scratch, (noon, "Europe/Istanbul"), &text)?;
    pass_by(&home)?;
    next_step(&home).await?;
    let bus = Arc::downgrade(home.bus());
    home.stop().await?;
    assert_eq!(home.bus().async_listeners(), []);
    hands.pass(hours(24));
    assert_eq!(within(asked.recv()).await?, None);
    drop(home);
    assert!(bus.upgrade().is_none(), "something still holds the bus");
    Ok(())
}

/// The timer runs in the home, wherever the rule comes from.
#[tokio::test]
async fn whoever_adds_a_rule_needs_no_runtime() -> TestResult {
    let scratch = Scratch::new()?;
    let half_past_six = datetime!(2027-06-01 06:30 +3);
    let (home, hands, mut asked) = home_with(&scratch, (half_past_six, "Europe/Istanbul"), "")?;
    let file = rules::from_text(BREAKFAST).map_err(|problems| format!("{problems:?}"))?;
    let rule = file.rules.into_iter().next().ok_or("one rule")?;
    let whoever = home.clone();
    let added = std::thread::spawn(move || whoever.automations().add(rule.config));
    added.join().map_err(|_| "the thread ended")??;
    hands.pass(minutes(45));
    assert_eq!(within(asked.recv()).await?, Some(ON));
    Ok(())
}

/// A time that is none would never come. The rule with the same id stays as
/// it was.
#[tokio::test]
async fn a_time_that_is_none_is_refused() -> TestResult {
    let scratch = Scratch::new()?;
    let half_past_six = datetime!(2027-06-01 06:30 +3);
    let (home, hands, mut asked) =
        home_with(&scratch, (half_past_six, "Europe/Istanbul"), BREAKFAST)?;
    let mut wrong = home.automations().get("breakfast").ok_or("a rule")?.config;
    wrong.triggers = vec![serde_json::from_value(
        serde_json::json!({ "platform": "time", "at": "25:00" }),
    )?];
    let why = "config invalid: `25:00` is no time of day".to_owned();
    let refused = home.automations().add(wrong);
    assert_eq!(refused, Err(Refused::Automation(why)));
    hands.pass(minutes(45));
    assert_eq!(within(asked.recv()).await?, Some(ON));
    Ok(())
}

/// Without another one the home goes by the clock of the computer.
#[tokio::test]
async fn a_home_says_by_which_clock_it_goes() -> TestResult {
    let scratch = Scratch::new()?;
    let home = scratch.home()?;
    assert_eq!(home.clock().zone(), Clock::system().zone());
    let off_by = home.clock().now() - OffsetDateTime::now_utc();
    assert!(off_by.whole_minutes().abs() < 10, "{off_by}");
    home.stop().await?;

    let new_year = datetime!(2027-01-01 00:00 +3);
    let (home, hands, _asked) = home_with(&scratch, (new_year, "Europe/Istanbul"), "")?;
    assert_eq!(home.clock().zone(), Some("Europe/Istanbul"));
    hands.pass(hours(30));
    home.report(MOTION, "on", Attributes::new())?;
    let now = home.clock().now();
    assert_eq!((now.day(), now.hour()), (2, 6));
    let state = home.states().get(MOTION).ok_or("the sensor has a state")?;
    let ago = now - state.last_changed;
    assert!((0..10).contains(&ago.whole_minutes()), "{ago}");
    assert_eq!(
        Clock::system().in_zone("Istanbul").err(),
        Some(UnknownZone("Istanbul".to_owned()))
    );
    Ok(())
}
