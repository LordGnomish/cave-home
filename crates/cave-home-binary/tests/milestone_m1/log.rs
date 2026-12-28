// SPDX-License-Identifier: Apache-2.0
//! What the log of the running program has about the rules, and at which level
//! of detail.

use crate::browser::Phone;
use crate::program::Program;
use crate::scratch::Scratch;
use crate::support::TestResult;
use crate::tasmota::wall_switch;
use std::fs;

/// The switch at the wall is asked for a number, and has none.
const WITHOUT_AN_ANSWER: &str = r#"
- alias: "Reading lamp when the switch at the wall goes on in the dark"
  triggers:
    - trigger: state
      entity_id: switch.wall_switch
      from: "off"
      to: "on"
  conditions:
    - condition: numeric_state
      entity_id: switch.wall_switch
      below: 20
  actions:
    - action: light.toggle
      target:
        entity_id: light.reading_lamp
"#;

/// A person learns why a rule does nothing, once and not whenever somebody
/// presses the switch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_condition_without_an_answer_is_one_line_from_the_level_of_warnings_on() -> TestResult {
    let expected = "cave-home: a condition has no answer and counts as not met — look at how it \
                    is written (error: condition \
                    error: the state of switch.wall_switch is not numeric)";
    let levels: [(&[&str], usize); 3] = [
        (&[], 1),
        (&["--log-level", "error"], 0),
        (&["--log-level", "trace"], 1),
    ];
    for (options, times) in levels {
        let folder = Scratch::new()?;
        fs::write(folder.path().join("automations.yaml"), WITHOUT_AN_ANSWER)?;
        let home = Program::run(folder.path(), options).await?;
        let mut phone = Phone::new(home.page()?);
        phone.sign_in(&home.for_people()?).await?;
        let mut page = phone.leave_open().await?;
        let wall = wall_switch().plug_in(&home.for_devices()?).await?;
        phone.sees(&mut page, "Wall switch", "Off").await?;
        for status in ["On", "Off", "On", "Off"] {
            wall.press()?;
            phone.sees(&mut page, "Wall switch", status).await?;
        }
        let said = home.stop().await?;
        let about = said.iter().filter(|line| line.contains("a condition"));
        let about: Vec<&str> = about.map(String::as_str).collect();
        assert_eq!(about, vec![expected; times], "{options:?}: {said:#?}");
    }
    Ok(())
}
