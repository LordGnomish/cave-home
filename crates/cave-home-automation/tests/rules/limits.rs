// SPDX-License-Identifier: Apache-2.0
//! Numbers that cross a limit, and templates that become true: a rule starts
//! at the moment this happens, and not again for as long as it stays so
//! (described at <https://www.home-assistant.io/docs/automation/trigger/>).

use std::time::{Duration, Instant};

use cave_home_automation::automation::{Action, Trigger};

use crate::forms::read;
use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

fn warmer_than(entity_id: &str, above: f64) -> Trigger {
    Trigger::NumericState {
        entity_id: entity_id.into(),
        above: Some(above),
        below: None,
    }
}

/// The boiler gets too hot. One message is enough, however often it says so
/// (described at <https://www.home-assistant.io/triggers/numeric_state/>).
#[tokio::test]
async fn a_value_that_stays_above_the_limit_starts_a_rule_once() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.set("sensor.boiler", "58")?;
    home.add(rule(
        "hot",
        vec![warmer_than("sensor.boiler", 75.0)],
        vec![],
        vec![call("notify", "me")],
    ))?;
    home.set("sensor.boiler", "76")?;
    assert_eq!(home.called().await, ["notify.me"]);
    home.set("sensor.boiler", "78")?;
    home.set("sensor.boiler", "79.5")?;
    home.set("switch.kettle", "on")?;
    assert_eq!(home.called().await, NOTHING, "it was above before");
    home.set("sensor.boiler", "70")?;
    home.set("sensor.boiler", "77")?;
    assert_eq!(home.called().await, ["notify.me"], "it crossed again");
    Ok(())
}

#[tokio::test]
async fn a_value_beyond_the_limit_when_the_rule_is_added_has_not_crossed_it() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.set("sensor.boiler", "80")?;
    home.add(rule(
        "hot",
        vec![
            warmer_than("sensor.boiler", 75.0),
            warmer_than("sensor.barrel", 0.0),
        ],
        vec![],
        vec![call("notify", "me")],
    ))?;
    home.set("sensor.boiler", "82")?;
    home.set("sensor.barrel", "20")?;
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}

/// A sensor that is gone has no value on either side; when it is back above
/// the limit, that counts (as in `triggers/numeric_state.py` of release
/// 2026.5.2, where `unavailable` and `unknown` do not match the limits).
#[tokio::test]
async fn a_sensor_that_comes_back_above_the_limit_starts_the_rule() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.set("sensor.boiler", "80")?;
    home.add(rule(
        "hot",
        vec![warmer_than("sensor.boiler", 75.0)],
        vec![],
        vec![call("notify", "me")],
    ))?;
    home.set("sensor.boiler", "unavailable")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("sensor.boiler", "80")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

/// What changes while a rule is turned off is no news when it is turned on.
#[tokio::test]
async fn a_rule_that_was_turned_off_knows_what_has_changed() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.set("sensor.boiler", "58")?;
    home.add(rule(
        "hot",
        vec![
            warmer_than("sensor.boiler", 75.0),
            Trigger::Template {
                value_template: "{{ is_state('light.a', 'on') }}".into(),
            },
        ],
        vec![],
        vec![call("notify", "me")],
    ))?;
    assert!(home.engine.disable("hot"));
    home.set("sensor.boiler", "76")?;
    home.set("light.a", "on")?;
    assert!(home.engine.enable("hot"));
    home.set("sensor.boiler", "78")?;
    home.set("light.b", "on")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("sensor.boiler", "70")?;
    home.set("sensor.boiler", "77")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

/// The same for a template: only the moment it becomes true counts
/// (described at <https://www.home-assistant.io/triggers/template/>).
#[tokio::test]
async fn a_template_that_stays_true_starts_a_rule_once() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    let both = "{{ is_state('light.a', 'on') and is_state('light.b', 'on') }}";
    home.add(rule(
        "both",
        vec![Trigger::Template {
            value_template: both.into(),
        }],
        vec![],
        vec![call("notify", "me")],
    ))?;
    home.set("light.a", "on")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("light.b", "on")?;
    assert_eq!(home.called().await, ["notify.me"]);
    home.set("sensor.garden_air", "12")?;
    home.set("sensor.garden_air", "13")?;
    assert_eq!(home.called().await, NOTHING, "both were on before");
    home.set("light.a", "off")?;
    home.set("light.a", "on")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

/// For a trigger more than `true` is a yes: `enable` is one, and so is every
/// number but 0 (the same page has the list).
#[tokio::test]
async fn a_template_trigger_takes_a_number_for_true() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.set("sensor.tumble_dryer", "0")?;
    home.add(rule(
        "power",
        vec![Trigger::Template {
            value_template: "{{ states('sensor.tumble_dryer') }}".into(),
        }],
        vec![],
        vec![call("notify", "me")],
    ))?;
    home.set("sensor.tumble_dryer", "5")?;
    assert_eq!(home.called().await, ["notify.me"]);
    home.set("sensor.tumble_dryer", "gone")?;
    home.set("sensor.tumble_dryer", "enable")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

/// What has happened before a rule waits does not end the wait (described at
/// <https://www.home-assistant.io/building-blocks/wait_for_trigger/>): a
/// boiler that is too hot already has to cool down first.
#[tokio::test(start_paused = true)]
async fn a_wait_for_a_value_waits_until_it_crosses_the_limit() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.set("sensor.boiler", "80")?;
    home.add(rule(
        "wait",
        vec![becomes_on("switch.kettle")],
        vec![],
        vec![
            Action::WaitForTrigger {
                trigger: warmer_than("sensor.boiler", 75.0),
                timeout_ms: Some(10_000),
            },
            call("notify", "me"),
        ],
    ))?;
    home.set("switch.kettle", "on")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("sensor.boiler", "82")?;
    assert_eq!(home.called().await, NOTHING, "it was above before");
    home.set("sensor.boiler", "70")?;
    home.set("sensor.boiler", "77")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

/// A trigger that does not listen to what the others do.
fn seven() -> Trigger {
    Trigger::Time { at: "07:00".into() }
}

/// A file of the largest size has thousands of rules. Adding one does not look
/// through the others, so it takes as long as in a home with few of them.
#[tokio::test(start_paused = true)]
async fn thousands_of_rules_are_added_one_by_one() -> TestResult {
    const MANY: usize = 4_000;
    const BATCH: usize = 200;
    let mut home = Home::with(&[])?.with_entities();
    let mut count = 0;
    let mut add = |home: &mut Home, rules: usize| -> Result<Duration, Box<dyn std::error::Error>> {
        let began = Instant::now();
        for _ in 0..rules {
            count += 1;
            let name = format!("many {count}");
            home.add(rule(&name, vec![seven()], vec![], vec![]))?;
        }
        Ok(began.elapsed())
    };
    // The quickest of several: something else may have the computer meanwhile.
    let mut quickest = |home: &mut Home| -> Result<Duration, Box<dyn std::error::Error>> {
        let mut best = Duration::MAX;
        for _ in 0..5 {
            best = best.min(add(home, BATCH)?);
        }
        Ok(best)
    };
    let few = quickest(&mut home)?;
    for number in 0..MANY {
        let name = format!("others {number}");
        home.add(rule(&name, vec![seven()], vec![], vec![]))?;
    }
    let many = quickest(&mut home)?;
    assert_eq!(home.states.all(Some("automation")).len(), MANY + 10 * BATCH);
    assert!(many < 4 * few, "{few:?}, then {many:?}");
    Ok(())
}

/// A device may say the largest number there is, for "without an end". That is
/// longer than a rule can wait, in a text and in a number, and is told.
#[tokio::test(start_paused = true)]
async fn a_wait_has_a_longest_time() -> TestResult {
    for steps in [
        "[{ delay: \"{{ states('sensor.x') | int }}\" }, { action: test.go }]",
        "[{ delay: { hours: \"{{ states('sensor.x') }}\" } }, { action: test.go }]",
        "[{ wait_template: \"{{ false }}\", timeout: \"{{ states('sensor.x') | int }}\" }, { action: \
         test.go }]",
    ] {
        for number in [
            "9223372036854775807",
            "18446744073709551615",
            "68719477",
            "1e300",
        ] {
            let mut home = Home::with(&["test.go"])?;
            home.set("sensor.x", number)?;
            let text = format!(
                "- id: a\n  triggers: {{ trigger: state, entity_id: light.a }}\n  actions: {steps}\n- id: \
                 b\n  triggers: {{ trigger: state, entity_id: light.a, to: \"on\", for: \"{{{{ \
                 states('sensor.x') | int }}}}\" }}\n  actions: [{{ action: test.go }}]\n"
            );
            for rule in read(&text)?.rules {
                home.add(rule.config)?;
            }
            home.set("light.a", "on")?;
            home.wait(5).await;
            assert_eq!(home.called().await, NOTHING, "{steps} {number}");
            let run = home.engine.get("a").ok_or("the rule is there")?;
            assert_eq!((run.run_count, run.error_count), (0, 1), "{steps} {number}");
        }
    }
    Ok(())
}
