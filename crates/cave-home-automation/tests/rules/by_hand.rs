// SPDX-License-Identifier: Apache-2.0
//! A rule that somebody starts by hand, as the action `automation.trigger` of
//! Home Assistant does (`async_trigger` in `components/automation/__init__.py`
//! of release 2026.5.2).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cave_home_automation::automation::conditions::ConditionStateValue;
use cave_home_automation::automation::{Action, AutomationConfig, Condition};
use cave_home_automation::clock::Clock;
use tokio::time::timeout;

use crate::support::{Home, NOTHING, Shop, TestResult, becomes_on, call, rule};

/// Water for the garden in the morning, for half an hour and only if it does
/// not rain.
fn watering() -> AutomationConfig {
    let dry = Condition::State {
        entity_id: "binary_sensor.rain".into(),
        state: ConditionStateValue::Single("off".into()),
    };
    let steps = vec![
        call("valve", "open"),
        Action::Delay {
            milliseconds: 1_800_000,
        },
        call("valve", "close"),
    ];
    rule(
        "watering",
        vec![becomes_on("switch.morning")],
        vec![dry],
        steps,
    )
}

fn home() -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::with(&["valve.open", "valve.close"])?;
    home.add(watering())?;
    Ok(home)
}

/// Whether the conditions count is for the person to say.
#[tokio::test(start_paused = true)]
async fn the_conditions_count_if_somebody_wants_them_to() -> TestResult {
    let mut home = home()?;
    home.set("binary_sensor.rain", "on")?;
    assert!(!home.engine.run_manual("watering", None, false).await?);
    assert_eq!(home.called().await, NOTHING, "it rains");
    assert!(home.engine.run_manual("watering", None, true).await?);
    assert_eq!(home.called().await, ["valve.open", "valve.close"]);
    home.set("binary_sensor.rain", "off")?;
    assert!(home.engine.run_manual("watering", None, false).await?);
    assert_eq!(home.called().await.len(), 2);
    let watering = home.engine.get("watering").ok_or("the rule is there")?;
    assert_eq!((watering.run_count, watering.error_count), (2, 0));
    assert!(watering.last_triggered.is_some());
    Ok(())
}

/// The valve must not close in the middle of the second half hour.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_at_work_does_not_start_beside_itself() -> TestResult {
    let mut home = home()?;
    home.set("binary_sensor.rain", "off")?;
    home.set("switch.morning", "on")?;
    assert_eq!(home.called().await, ["valve.open"]);
    let refused = home.engine.run_manual("watering", None, true).await;
    let error = refused.err().ok_or("it was started twice")?;
    assert_eq!(
        error.to_string(),
        "the automation is still running: watering"
    );
    let closed = home.next_call().await.ok_or("the valve closes")?;
    assert_eq!(closed.action, "valve.close");
    assert_eq!(home.called().await, NOTHING);
    assert!(home.engine.run_manual("watering", None, true).await?);
    Ok(())
}

/// Turned off, a rule does nothing by itself, and somebody can start it all
/// the same. To turn it off ends what it does then as well.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_turned_off_can_be_started() -> TestResult {
    let mut home = home()?;
    assert!(home.engine.disable("watering"));
    assert!(home.engine.run_manual("watering", None, true).await?);
    assert_eq!(home.called().await, ["valve.open", "valve.close"]);

    let by_hand = home.engine.run_manual("watering", None, true);
    let somebody = async {
        tokio::time::sleep(Duration::from_secs(60)).await;
        home.engine.disable("watering")
    };
    let (ended, was_there) = tokio::join!(by_hand, somebody);
    assert!(was_there);
    let error = ended.err().ok_or("it went on")?;
    assert_eq!(
        error.to_string(),
        "the automation was ended before its last step: watering"
    );
    home.wait(3600).await;
    assert_eq!(home.called().await, ["valve.open"]);
    Ok(())
}

/// Nobody can start a rule that is taken away, although the engine still
/// knows what it was.
#[tokio::test(start_paused = true)]
async fn a_rule_that_is_taken_away_cannot_be_started() -> TestResult {
    let mut home = home()?;
    home.remove_first();
    assert!(home.engine.get("watering").is_some());
    let refused = home.engine.run_manual("watering", None, true).await;
    let error = refused.err().ok_or("it was started")?;
    assert_eq!(error.to_string(), "unknown automation: watering");
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}

/// What goes wrong is told to whoever started it, and counts as ever.
#[tokio::test]
async fn an_error_comes_back() -> TestResult {
    let mut home = Home::with(&[])?;
    home.add(rule("fails", vec![], vec![], vec![call("nobody", "knows")]))?;
    let error = home.engine.run_manual("fails", None, true).await.err();
    let error = error.ok_or("there is no such action")?;
    assert_eq!(error.to_string(), "service nobody.knows not found");
    let fails = home.engine.get("fails").ok_or("the rule is there")?;
    assert_eq!((fails.run_count, fails.error_count), (0, 1));
    Ok(())
}

/// The run belongs to the home, not to whoever waits for its end.
#[tokio::test(start_paused = true)]
async fn it_goes_on_when_nobody_waits_for_it() -> TestResult {
    let mut home = home()?;
    let by_hand = home.engine.run_manual("watering", None, true);
    let waited = timeout(Duration::from_secs(60), by_hand).await;
    assert!(waited.is_err(), "it takes half an hour");
    assert_eq!(home.called().await, ["valve.open"]);
    let closed = home.next_call().await.ok_or("the valve closes")?;
    assert_eq!(closed.action, "valve.close");
    Ok(())
}

/// It is no event that starts it, so it waits for its turn, and nothing starts
/// where nobody has a turn any more.
#[tokio::test(start_paused = true)]
async fn it_begins_in_its_turn() -> TestResult {
    let shop = Arc::new(Shop::default());
    let mut home = Home::on(
        shop.clone(),
        Clock::system(),
        &["valve.open", "valve.close"],
    )?;
    home.add(watering())?;
    assert!(home.engine.run_manual("watering", None, true).await?);
    assert_eq!(shop.turns.load(Ordering::SeqCst), 1);
    shop.is_shut.store(true, Ordering::SeqCst);
    let refused = home.engine.run_manual("watering", None, true).await;
    let error = refused.err().ok_or("it was started")?;
    assert_eq!(error.to_string(), "nothing starts any more in this home");
    assert_eq!(home.called().await.len(), 2);
    Ok(())
}
