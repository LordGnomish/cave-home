// SPDX-License-Identifier: Apache-2.0
//! A rule that waits for something in the middle of its steps.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cave_home_automation::automation::conditions::ConditionStateValue;
use cave_home_automation::automation::{Action, Condition, Trigger};
use cave_home_automation::clock::{Clock, TestClock};
use cave_home_automation::script::{ChooseBranch, Script, ScriptContext};
use serde_json::json;
use time::macros::datetime;

use crate::forms::read;
use crate::support::{Before, Home, NOTHING, Shop, TestResult, becomes_on, call, rule};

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

const BUTTON: &str = "binary_sensor.button";

fn is(entity_id: &str, state: &str) -> Condition {
    Condition::State {
        entity_id: entity_id.into(),
        state: ConditionStateValue::Single(state.into()),
    }
}

/// Waits until the button is let go, for half a second.
fn let_go() -> Action {
    Action::WaitForTrigger {
        trigger: Trigger::State {
            entity_id: BUTTON.into(),
            from: None,
            to: Some("off".into()),
        },
        timeout_ms: Some(500),
    }
}

/// A home with the rule `press`, which does `steps` when somebody presses the
/// button.
fn home_with(steps: Vec<Action>) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::with(&["light.toggle", "light.dim"])?;
    home.add(rule("press", vec![becomes_on(BUTTON)], vec![], steps))?;
    home.set("light.stairs", "off")?;
    home.set(BUTTON, "off")?;
    Ok(home)
}

/// Both messages of a short press arrive before the rule has had its first
/// turn, and it knows that the button has been let go. It is the same when the
/// wait stands at the beginning of a block: in Home Assistant a rule gets as
/// far as its first wait before the next message is read
/// (`create_eager_task` in `Script.async_run`, release 2026.5.2).
#[tokio::test(start_paused = true)]
async fn a_change_right_behind_the_first_is_not_missed() -> TestResult {
    let toggle = || call("light", "toggle");
    let steps = || vec![let_go(), toggle()];
    let when = |condition, then, otherwise| Action::If {
        condition,
        then,
        otherwise,
    };
    let dark = || is("light.stairs", "off");
    let options = |default| Action::Choose {
        choose: vec![ChooseBranch {
            conditions: vec![is("light.stairs", "on")],
            sequence: vec![call("light", "dim")],
        }],
        default,
    };
    for (name, steps) in [
        ("at the beginning", steps()),
        ("in `then`", vec![when(dark(), steps(), vec![])]),
        (
            "in `else`",
            vec![when(is("light.stairs", "on"), vec![], steps())],
        ),
        ("in the default of `choose`", vec![options(steps())]),
        (
            "in an option of `choose`",
            vec![Action::Choose {
                choose: vec![ChooseBranch {
                    conditions: vec![dark()],
                    sequence: steps(),
                }],
                default: vec![],
            }],
        ),
        (
            "in `repeat`",
            vec![Action::Repeat {
                count: 1,
                sequence: steps(),
            }],
        ),
        (
            "behind blocks in which nothing happens",
            vec![
                when(dark(), vec![], vec![]),
                options(vec![]),
                Action::Repeat {
                    count: 0,
                    sequence: vec![call("light", "dim")],
                },
                let_go(),
                toggle(),
            ],
        ),
        (
            "in a block in a block",
            vec![options(vec![when(dark(), steps(), vec![])])],
        ),
    ] {
        let mut home = home_with(steps)?;
        home.set(BUTTON, "on")?;
        home.set(BUTTON, "off")?;
        assert_eq!(home.called().await, ["light.toggle"], "{name}");
        let press = home.engine.get("press").ok_or("the rule is there")?;
        assert_eq!((press.run_count, press.error_count), (1, 0), "{name}");
    }
    Ok(())
}

/// Which way a rule takes is decided when it starts, not some time later.
#[tokio::test(start_paused = true)]
async fn the_way_to_the_first_wait_is_that_of_the_moment_it_starts() -> TestResult {
    let mut home = home_with(vec![Action::If {
        condition: is("light.stairs", "off"),
        then: vec![let_go(), call("light", "toggle")],
        otherwise: vec![call("light", "dim")],
    }])?;
    home.set(BUTTON, "on")?;
    home.set("light.stairs", "on")?;
    home.set(BUTTON, "off")?;
    assert_eq!(home.called().await, ["light.toggle"]);
    home.set(BUTTON, "on")?;
    assert_eq!(home.called().await, ["light.dim"]);
    Ok(())
}

/// A repetition looks again each time, and so does a wait that comes later:
/// the button has been let go before, and the rule waits for the next time.
#[tokio::test(start_paused = true)]
async fn only_the_first_wait_begins_ahead() -> TestResult {
    let mut home = home_with(vec![Action::Repeat {
        count: 2,
        sequence: vec![let_go(), call("light", "toggle")],
    }])?;
    home.set(BUTTON, "on")?;
    home.set(BUTTON, "off")?;
    assert_eq!(home.called().await, ["light.toggle"]);
    home.set(BUTTON, "on")?;
    assert_eq!(home.called().await, NOTHING);
    home.set(BUTTON, "off")?;
    assert_eq!(home.called().await, ["light.toggle"]);
    Ok(())
}

/// What is decided ahead is for the first time around. The second time the
/// rule decides again, and what comes behind the repetition for itself.
#[tokio::test(start_paused = true)]
async fn a_repetition_decides_again_each_time() -> TestResult {
    let when_on = |entity_id: &str, then, otherwise| Action::If {
        condition: is(entity_id, "on"),
        then,
        otherwise,
    };
    let mut home = home_with(vec![
        Action::Repeat {
            count: 2,
            sequence: vec![when_on(BUTTON, vec![], vec![call("light", "dim")])],
        },
        when_on(
            "light.stairs",
            vec![call("light", "dim")],
            vec![let_go(), call("light", "toggle")],
        ),
    ])?;
    home.set(BUTTON, "on")?;
    assert_eq!(home.called().await, NOTHING, "it waits");
    home.set(BUTTON, "off")?;
    assert_eq!(home.called().await, ["light.toggle"]);
    Ok(())
}

/// Half a second is half a second from the press on, also if the computer has
/// been busy in the meantime.
#[tokio::test(start_paused = true)]
async fn the_time_of_the_first_wait_counts_from_the_start() -> TestResult {
    let hands = TestClock::at(datetime!(2021-12-24 18:00:00 +3));
    let mut home = Home::by(hands.clock(), &["light.toggle"])?;
    let steps = vec![let_go(), call("light", "toggle")];
    home.add(rule("press", vec![becomes_on(BUTTON)], vec![], steps))?;
    home.set(BUTTON, "on")?;
    hands.pass(Duration::from_secs(1));
    assert_eq!(home.called().await, NOTHING);
    home.set(BUTTON, "off")?;
    assert_eq!(home.called().await, NOTHING);
    let press = home.engine.get("press").ok_or("the rule is there")?;
    assert_eq!((press.run_count, press.error_count), (0, 1));
    Ok(())
}

/// The first wait begins in the turn of whoever changed the state. A later one
/// asks for its own: nobody changes anything between its look at the states
/// and the moment from which it hears of them.
#[tokio::test(start_paused = true)]
async fn a_later_wait_begins_in_its_turn() -> TestResult {
    let shop = Arc::new(Shop::default());
    let turns = || shop.turns.load(Ordering::SeqCst);
    let mut home = Home::on(shop.clone(), Clock::system(), &["light.toggle"])?;
    let steps = vec![
        let_go(),
        call("light", "toggle"),
        let_go(),
        call("light", "toggle"),
    ];
    home.add(rule("press", vec![becomes_on(BUTTON)], vec![], steps))?;
    home.set(BUTTON, "on")?;
    assert_eq!(turns(), 0);
    home.set(BUTTON, "off")?;
    assert_eq!(home.called().await, ["light.toggle"]);
    assert_eq!(turns(), 1);
    home.set(BUTTON, "on")?;
    home.set(BUTTON, "off")?;
    assert_eq!(home.called().await, ["light.toggle"]);
    Ok(())
}

/// A lamp answers between the look at the template and the moment from which
/// the step listens. The step has not missed it.
#[tokio::test(start_paused = true)]
async fn a_template_that_becomes_true_in_between_is_seen() -> TestResult {
    let bus = Arc::new(Before::default());
    let mut home = Home::on(bus.clone(), Clock::system(), &["test.go"])?;
    home.set("light.a", "off")?;
    let text = r#"
- alias: A
  triggers: { trigger: event, event_type: go }
  actions:
    - delay: 1
    - wait_template: "{{ is_state('light.a', 'on') }}"
    - action: test.go
      data: { done: "{{ wait.completed }}" }
"#;
    for rule in read(text)?.rules {
        home.add(rule.config)?;
    }
    home.send("go", json!({}));
    let states = home.states.clone();
    bus.once(move || {
        let on = states.async_set("light.a", "on", BTreeMap::new(), false, None);
        assert!(on.is_ok());
    });
    home.wait(5).await;
    let calls = home.calls().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].data, json!({ "done": true }));
    Ok(())
}

/// Whoever has steps from a text runs them whole, with values of its own.
#[tokio::test(start_paused = true)]
async fn the_steps_of_a_plan_are_run_with_values() -> TestResult {
    let mut home = Home::with(&["lock.unlock", "test.say"])?;
    let text = r#"
- alias: A
  variables: { who: nobody, door: none, greeting: "Hello {{ who }}" }
  triggers: { trigger: event, event_type: go }
  actions:
    - action: test.say
      data: { text: "{{ greeting }}, {{ door }}" }
    - condition: state
      entity_id: lock.a
      attribute: door
      state: shut
    - action: lock.unlock
"#;
    let mut rules = read(text)?.rules.into_iter();
    let plan = rules.next().and_then(|rule| rule.config.plan);
    let script = Script::of_plan("A", *plan.ok_or("it says more than the lists")?);
    let around = ScriptContext::new(
        home.states.clone(),
        home.services.clone(),
        home.bus(),
        Arc::default(),
    );
    let given = json!({ "who": "Ayla", "door": "front" });
    let given = given.as_object().ok_or("names with values")?;
    home.set_with("lock.a", "locked", &[("door", json!("open"))])?;
    script.run_with(&around, None, given).await?;
    let calls = home.calls().await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].data, json!({ "text": "Hello Ayla, front" }));
    home.set_with("lock.a", "locked", &[("door", json!("shut"))])?;
    script.run_with(&around, None, given).await?;
    assert_eq!(home.called().await, ["test.say", "lock.unlock"]);
    Ok(())
}
