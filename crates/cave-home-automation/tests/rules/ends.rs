// SPDX-License-Identifier: Apache-2.0
//! What ends a rule before its last step: somebody turns it off, puts another
//! one in its place or takes it away. In Home Assistant, release 2026.5.2, a
//! rule stops there as well (`_async_disable` and `async_will_remove_from_hass`
//! in `components/automation/__init__.py`).

use cave_home_automation::automation::{Action, AutomationConfig, Trigger};
use serde_json::json;
use time::macros::datetime;
use tokio::runtime::Handle;

use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

const MINUTE: u64 = 60;

/// The light in the hall for `minutes` when somebody passes the sensor.
fn hall(minutes: u64) -> AutomationConfig {
    let steps = vec![
        call("light", "on"),
        Action::Delay {
            milliseconds: minutes * MINUTE * 1000,
        },
        call("light", "off"),
    ];
    rule(
        "hall",
        vec![becomes_on("binary_sensor.hall")],
        vec![],
        steps,
    )
}

fn home() -> Result<Home, Box<dyn std::error::Error>> {
    let evening = datetime!(2026-12-24 20:00:00 +3);
    Home::at(evening, "Europe/Istanbul", &["light.on", "light.off"])
}

/// Somebody passes the sensor.
fn pass(home: &Home) -> TestResult {
    home.set("binary_sensor.hall", "off")?;
    home.set("binary_sensor.hall", "on")
}

fn tasks() -> usize {
    Handle::current().metrics().num_alive_tasks()
}

#[tokio::test(start_paused = true)]
async fn a_rule_that_is_turned_off_stops_in_the_middle() -> TestResult {
    let mut home = home()?;
    home.add(hall(5))?;
    let before = tasks();
    pass(&home)?;
    assert_eq!(home.called().await, ["light.on"]);
    home.wait(2 * MINUTE).await;
    assert!(home.engine.disable("hall"));
    assert_eq!(home.moments(10 * MINUTE).await, NOTHING);
    assert_eq!(tasks(), before, "nothing of it is left");
    let hall = home.engine.get("hall").ok_or("the rule is there")?;
    assert_eq!((hall.run_count, hall.error_count), (0, 0));
    // Turned on again it begins from its first step, and ends as it should.
    assert!(home.engine.enable("hall"));
    assert_eq!(home.moments(10 * MINUTE).await, NOTHING);
    pass(&home)?;
    assert_eq!(home.called().await, ["light.on"]);
    let off = home.next_call().await.ok_or("the light goes off")?;
    assert_eq!(off.action, "light.off");
    Ok(())
}

/// A rule waits for something that never comes, and whatever else happens
/// finds it at work. Off and on again, and it is free: at once, before the
/// task that waited has gone.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_stuck_is_free_after_off_and_on() -> TestResult {
    let mut home = home()?;
    let taken_out = Trigger::Event {
        event_type: "washing_taken_out".into(),
        event_data: None,
    };
    let steps = vec![
        call("light", "on"),
        Action::WaitForTrigger {
            trigger: taken_out,
            timeout_ms: None,
        },
        call("light", "off"),
    ];
    let washing = rule(
        "washing",
        vec![becomes_on("binary_sensor.hall")],
        vec![],
        steps,
    );
    home.add(washing)?;
    pass(&home)?;
    assert_eq!(home.called().await, ["light.on"]);
    pass(&home)?;
    assert_eq!(home.called().await, NOTHING, "it still waits");
    assert!(home.engine.disable("washing"));
    assert!(home.engine.enable("washing"));
    pass(&home)?;
    assert_eq!(home.called().await, ["light.on"]);
    home.send("washing_taken_out", json!({}));
    assert_eq!(home.called().await, ["light.off"], "one of them waited");
    Ok(())
}

/// Two minutes after somebody has passed, another rule takes the place of the
/// one that is at work. The light belongs to the new one from then on.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_replaced_ends() -> TestResult {
    let mut home = home()?;
    home.add(hall(5))?;
    pass(&home)?;
    home.wait(2 * MINUTE).await;
    assert_eq!(home.called().await, ["light.on"]);
    home.add(hall(30))?;
    home.remove_first();
    home.wait(MINUTE).await;
    pass(&home)?;
    assert_eq!(home.called().await, ["light.on"]);
    assert_eq!(home.moments(30 * MINUTE - 1).await, NOTHING);
    assert_eq!(home.moments(1).await, ["2026-12-24 20:33:00 +03:00"]);
    let hall = home.engine.get("hall").ok_or("the rule is there")?;
    assert_eq!(
        (hall.run_count, hall.error_count),
        (1, 0),
        "that of the new one"
    );
    Ok(())
}

/// In the middle of something it repeats.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_taken_away_ends() -> TestResult {
    let mut home = home()?;
    let blink = Action::Repeat {
        count: 200,
        sequence: vec![call("light", "on"), Action::Delay { milliseconds: 1000 }],
    };
    let before = tasks();
    home.add(rule(
        "blink",
        vec![becomes_on("binary_sensor.hall")],
        vec![],
        vec![blink, call("light", "off")],
    ))?;
    pass(&home)?;
    assert_eq!(home.moments(4).await.len(), 5);
    home.remove_first();
    assert_eq!(home.moments(10 * MINUTE).await.len(), 0);
    assert_eq!(tasks(), before);
    pass(&home)?;
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}
