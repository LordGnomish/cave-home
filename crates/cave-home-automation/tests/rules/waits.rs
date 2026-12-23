// SPDX-License-Identifier: Apache-2.0
//! A rule that waits for something in the middle of its steps.

use cave_home_automation::automation::{Action, Trigger};
use serde_json::json;

use crate::support::{Home, NOTHING, TestResult, becomes_on, call, rule};

/// The washing machine is switched on, and the rule waits until somebody has
/// taken the washing out: for an event, not for a change of a state. The form
/// is described at
/// <https://www.home-assistant.io/building-blocks/wait_for_trigger/>.
#[tokio::test(start_paused = true)]
async fn a_wait_for_an_event_ends_with_that_event() -> TestResult {
    let mut home = Home::with(&["notify.me"])?;
    home.add(rule(
        "wait",
        vec![becomes_on("switch.washing_machine")],
        vec![],
        vec![
            Action::WaitForTrigger {
                trigger: Trigger::Event {
                    event_type: "washing_taken_out".into(),
                    event_data: None,
                },
                timeout_ms: Some(10_000),
            },
            call("notify", "me"),
        ],
    ))?;
    home.set("switch.washing_machine", "on")?;
    assert_eq!(home.called().await, NOTHING);
    home.send("washing_taken_out", json!({}));
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}
