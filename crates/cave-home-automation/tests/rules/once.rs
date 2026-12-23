// SPDX-License-Identifier: Apache-2.0
//! How often a rule runs at a time.

use cave_home_automation::automation::Action;

use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

/// What starts a rule that is still at work is written to the log and does
/// nothing else. The mode is `single`, which a rule has if it names none
/// (described at <https://www.home-assistant.io/docs/automation/modes/>).
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_still_running_does_not_start_again() -> TestResult {
    let mut home = Home::with(&["fan.turn_on", "fan.turn_off"])?;
    home.add(rule(
        "steam",
        vec![
            becomes_on("binary_sensor.shower"),
            becomes_on("binary_sensor.bath_tap"),
        ],
        vec![],
        vec![
            call("fan", "turn_on"),
            Action::Delay {
                milliseconds: 480_000,
            },
            call("fan", "turn_off"),
        ],
    ))?;
    home.set("binary_sensor.shower", "on")?;
    assert_eq!(home.called().await, ["fan.turn_on"]);
    home.set("binary_sensor.shower", "off")?;
    home.set("binary_sensor.shower", "on")?;
    home.set("binary_sensor.bath_tap", "on")?;
    assert_eq!(home.called().await, NOTHING, "the steam is still there");
    let next = home.next_call().await.ok_or("the fan stops")?;
    assert_eq!(next.action, "fan.turn_off");
    assert_eq!(home.called().await, NOTHING, "there was one run");

    home.set("binary_sensor.shower", "off")?;
    home.set("binary_sensor.shower", "on")?;
    assert_eq!(home.called().await, ["fan.turn_on"], "it is free again");
    Ok(())
}

#[tokio::test]
async fn a_run_that_fails_leaves_the_rule_free_for_the_next() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.add(rule(
        "fails",
        vec![becomes_on("switch.kettle")],
        vec![],
        vec![call("notify", "me"), call("nobody", "knows")],
    ))?;
    for _ in 0..2 {
        home.set("switch.kettle", "off")?;
        home.set("switch.kettle", "on")?;
        assert_eq!(home.called().await, ["notify.me"]);
    }
    let failed = home.engine.get("fails").ok_or("the rule is there")?;
    assert_eq!((failed.run_count, failed.error_count), (0, 2));
    Ok(())
}
