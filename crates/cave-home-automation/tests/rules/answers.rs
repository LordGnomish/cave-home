// SPDX-License-Identifier: Apache-2.0
//! Conditions: what meets them, and what happens when there is no answer.

use cave_home_automation::automation::conditions::ConditionStateValue;
use cave_home_automation::automation::{Action, Condition};
use cave_home_automation::script::ChooseBranch;

use crate::support::{Home, TestResult, becomes_on, call, rule};

fn colder_than(entity_id: &str, below: f64) -> Condition {
    Condition::NumericState {
        entity_id: entity_id.into(),
        above: None,
        below: Some(below),
    }
}

/// A template in a condition has to say `true`; what a person would take for a
/// yes is none (described at
/// <https://www.home-assistant.io/conditions/template/>).
#[tokio::test]
async fn a_template_condition_takes_true_and_nothing_else() -> TestResult {
    let home = Home::with(&[])?;
    for (template, met) in [
        ("{{ is_state('switch.kettle', 'on') }}", true),
        ("{{ 'TRUE' }}", true),
        ("{{ states('switch.kettle') }}", false),
        ("{{ 1 }}", false),
        ("{{ 'yes' }}", false),
    ] {
        home.set("switch.kettle", "on")?;
        let condition = Condition::Template {
            value_template: template.into(),
        };
        assert_eq!(condition.evaluate(&home.states)?, met, "{template}");
    }
    Ok(())
}

/// A sensor that is gone, or has not said anything yet, is beyond no limit
/// (described at <https://www.home-assistant.io/conditions/numeric_state/>).
/// That is an answer and no error, so its opposite is met.
#[tokio::test]
async fn a_number_that_is_not_there_does_not_meet_a_limit() -> TestResult {
    let home = Home::with(&[])?;
    for state in ["unavailable", "unknown"] {
        home.set("sensor.garden_air", state)?;
        assert!(!colder_than("sensor.garden_air", 5.0).evaluate(&home.states)?);
        let not = Condition::Not {
            conditions: vec![colder_than("sensor.garden_air", 5.0)],
        };
        assert!(not.evaluate(&home.states)?, "{state}");
    }
    Ok(())
}

/// A condition that cannot be answered is not met; the rule goes on with the
/// next option, the default actions or the `else` (`helpers/script.py` of
/// release 2026.5.2, `_test_conditions`).
#[tokio::test]
async fn a_condition_without_an_answer_is_not_met() -> TestResult {
    let mut home = Home::with(&["heating.on", "heating.off", "heating.default"])?;
    home.set("sensor.garden_air", "broken")?;
    let is_on = Condition::State {
        entity_id: "switch.kettle".into(),
        state: ConditionStateValue::Single("on".into()),
    };
    home.add(rule(
        "heating",
        vec![becomes_on("switch.kettle")],
        vec![],
        vec![
            Action::Choose {
                choose: vec![
                    ChooseBranch {
                        conditions: vec![colder_than("sensor.garden_air", 5.0)],
                        sequence: vec![call("heating", "on")],
                    },
                    ChooseBranch {
                        conditions: vec![is_on],
                        sequence: vec![call("heating", "default")],
                    },
                ],
                default: vec![],
            },
            Action::If {
                condition: colder_than("sensor.garden_air", 5.0),
                then: vec![call("heating", "on")],
                otherwise: vec![call("heating", "off")],
            },
        ],
    ))?;
    home.set("switch.kettle", "on")?;
    assert_eq!(home.called().await, ["heating.default", "heating.off"]);
    Ok(())
}
