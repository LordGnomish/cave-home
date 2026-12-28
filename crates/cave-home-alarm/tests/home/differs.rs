// SPDX-License-Identifier: Apache-2.0
//! What is different from Home Assistant, on purpose.

use crate::support::{HOUSE, House, TestResult};
use serde_json::{Value, json};

/// The siren is not silenced by whoever finds the page open.
#[tokio::test(start_paused = true)]
async fn an_alarm_that_goes_off_is_not_silenced_without_its_code() -> TestResult {
    let text = format!("{HOUSE}    code_arm_required: false\n");
    let house = House::new(&text)?;
    house.ask("arm_away", None).await?;
    assert_eq!(house.after(40).await, "armed_away");
    house.ask("trigger", None).await?;
    for state in ["pending", "triggered"] {
        assert_eq!(house.state(), state);
        for code in [None, Some("1111")] {
            let said = house.refuses("arm_home", code).await?;
            assert!(said.contains("code"), "{said}");
            assert_eq!(house.state(), state);
        }
        house.after(20).await;
    }
    house.ask("arm_home", Some("2580")).await?;
    assert_eq!(house.state(), "arming");
    // It was armed before it went off, and that is what stands there.
    assert_eq!(house.attribute("previous_state"), json!("armed_away"));
    house.stop().await
}

#[tokio::test(start_paused = true)]
async fn an_alarm_that_was_disarmed_by_itself_can_sound_again() -> TestResult {
    let text = format!("{HOUSE}    disarm_after_trigger: true\n");
    let house = House::new(&text)?;
    for _ in 0..2 {
        house.ask("trigger", None).await?;
        assert_eq!(house.after(20).await, "triggered");
        // Once more changes nothing.
        house.ask("trigger", None).await?;
        assert_eq!(house.after(99).await, "triggered");
        assert_eq!(house.after(1).await, "disarmed");
    }
    house.stop().await
}

#[tokio::test(start_paused = true)]
async fn an_alarm_without_a_code_asks_for_none() -> TestResult {
    let house = House::new("alarm_control_panel: {platform: manual, name: House}\n")?;
    assert_eq!(house.attribute("code_arm_required"), json!(false));
    assert_eq!(house.attribute("code_format"), Value::Null);
    house.ask("arm_night", None).await?;
    assert_eq!(house.after(60).await, "armed_night");
    house.ask("trigger", None).await?;
    house.ask("arm_home", None).await?;
    house.ask("disarm", None).await?;
    assert_eq!(house.state(), "disarmed");
    house.stop().await
}

#[tokio::test(start_paused = true)]
async fn whoever_changes_their_mind_while_leaving_begins_again() -> TestResult {
    let house = House::new(HOUSE)?;
    house.ask("arm_away", Some("2580")).await?;
    house.after(30).await;
    house.ask("arm_night", Some("2580")).await?;
    assert_eq!(house.attribute("previous_state"), json!("disarmed"));
    assert_eq!(house.attribute("next_state"), json!("armed_night"));
    assert_eq!(house.after(39).await, "arming");
    assert_eq!(house.after(1).await, "armed_night");
    house.stop().await
}

/// Two people at once: one after the other, and what the home hears is what was.
#[tokio::test(start_paused = true)]
async fn two_people_at_once_do_it_one_after_the_other() -> TestResult {
    let house = House::new(HOUSE)?;
    house.heard();
    let code = Some("2580");
    let (one, other, third) = tokio::join!(
        house.ask("arm_away", code),
        house.ask("trigger", None),
        house.ask("disarm", code),
    );
    one?;
    other?;
    third?;
    let (states, _) = house.heard();
    let mut before = json!("disarmed");
    for state in &states {
        if state[1]["previous_state"] != Value::Null && before == json!("disarmed") {
            assert_eq!(state[1]["previous_state"], json!("disarmed"), "{states:?}");
        }
        before = state[0].clone();
    }
    assert_eq!(json!(house.state()), before);
    // Whatever came last counts, and nothing of the others comes back.
    let last = house.state();
    if last == "disarmed" {
        assert_eq!(house.after(500).await, "disarmed");
    }
    house.stop().await
}
