// SPDX-License-Identifier: Apache-2.0
//! Conditions: what meets them, and what happens when there is no answer.

use cave_home_automation::HassError;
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

fn is(entity_id: &str, state: &str) -> Condition {
    Condition::State {
        entity_id: entity_id.into(),
        state: ConditionStateValue::Single(state.into()),
    }
}

/// `or` is met as soon as one of its parts is, `and` is not as soon as one is
/// not, and `not` is not as soon as one is. A part without an answer counts
/// only when none of the others decides (`OrConditionChecker`,
/// `AndConditionChecker` and `NotConditionChecker` in `helpers/condition.py`
/// of release 2026.5.2).
#[tokio::test]
async fn a_part_without_an_answer_counts_only_if_no_other_decides() -> TestResult {
    let home = Home::with(&[])?;
    home.set("binary_sensor.rain", "on")?;
    home.set("sensor.wind", "defect")?;
    home.set("sensor.gusts", "none")?;
    let yes = || is("binary_sensor.rain", "on");
    let no = || is("binary_sensor.rain", "off");
    let wind = || colder_than("sensor.wind", 12.0);
    let gusts = || colder_than("sensor.gusts", 12.0);
    let or = |conditions| Condition::Or { conditions };
    let and = |conditions| Condition::And { conditions };
    let not = |conditions| Condition::Not { conditions };
    let first = "entity sensor.wind state 'defect' is not numeric";
    for (condition, expected) in [
        (or(vec![wind(), yes()]), Ok(true)),
        (or(vec![no(), wind(), yes()]), Ok(true)),
        (or(vec![wind(), no(), gusts()]), Err(first)),
        (and(vec![wind(), no()]), Ok(false)),
        (and(vec![yes(), wind(), gusts(), yes()]), Err(first)),
        (not(vec![wind(), yes()]), Ok(false)),
        (not(vec![no(), wind(), gusts()]), Err(first)),
        (not(vec![and(vec![wind(), no()])]), Ok(true)),
        (or(vec![not(vec![wind()]), and(vec![yes()])]), Ok(true)),
    ] {
        let answer = condition.evaluate(&home.states);
        let written = serde_json::to_string(&condition)?;
        match (answer, expected) {
            (Ok(answer), Ok(expected)) => assert_eq!(answer, expected, "{written}"),
            (Err(HassError::ConditionError(why)), Err(expected)) => {
                assert_eq!(why, expected, "{written}");
            }
            (answer, _) => return Err(format!("{written}: {answer:?}").into()),
        }
    }
    Ok(())
}

/// Nobody can say anything about an entity that does not exist: neither that
/// it is on nor that it is not (`state` and `async_numeric_state` in the same
/// file). One that is there and says nothing is another matter.
#[tokio::test]
async fn an_entity_that_does_not_exist_is_no_answer() -> TestResult {
    let home = Home::with(&[])?;
    let bedroom = "binary_sensor.bedrom_window";
    let lasting = Condition::Lasting {
        entity_id: bedroom.into(),
        state: ConditionStateValue::Single("on".into()),
        milliseconds: 5_000,
    };
    for condition in [is(bedroom, "on"), colder_than(bedroom, 5.0), lasting] {
        for condition in [
            condition.clone(),
            Condition::Not {
                conditions: vec![condition],
            },
        ] {
            let answer = condition.evaluate(&home.states);
            assert!(
                matches!(&answer, Err(HassError::ConditionError(why))
                    if why == "unknown entity binary_sensor.bedrom_window"),
                "{answer:?}"
            );
        }
    }
    Ok(())
}

/// The heating goes on if the window is not open. Somebody has mistyped the
/// window: the heating stays off instead of heating the garden, and a step
/// with `if` takes the other way.
#[tokio::test]
async fn a_rule_does_not_act_against_a_window_it_does_not_find() -> TestResult {
    let mut home = Home::with(&["heating.on", "heating.off"])?;
    home.set("binary_sensor.bedroom_window", "on")?;
    let shut = || Condition::Not {
        conditions: vec![is("binary_sensor.bedrom_window", "on")],
    };
    home.add(rule(
        "guarded",
        vec![becomes_on("switch.morning")],
        vec![shut()],
        vec![call("heating", "on")],
    ))?;
    home.add(rule(
        "asks",
        vec![becomes_on("switch.morning")],
        vec![],
        vec![Action::If {
            condition: shut(),
            then: vec![call("heating", "on")],
            otherwise: vec![call("heating", "off")],
        }],
    ))?;
    home.set("switch.morning", "on")?;
    assert_eq!(home.called().await, ["heating.off"]);
    Ok(())
}
