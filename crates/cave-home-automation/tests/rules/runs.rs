// SPDX-License-Identifier: Apache-2.0
//! From the text a person writes to the action that is called: the text is
//! read, the rules go to the engine, a state changes.

use cave_home_automation::rules::Rule;
use serde_json::json;

use crate::forms::read;
use crate::support::{Call, Home, NOTHING, TestResult};

/// A home that runs the rules of `text`.
fn home_with(text: &str, actions: &[&str]) -> Result<Home, Box<dyn std::error::Error>> {
    let mut home = Home::with(actions)?;
    for Rule { config, .. } in read(text)?.rules {
        home.add(config)?;
    }
    Ok(home)
}

/// Milestone M1: "an automation can toggle it from a state-change event".
#[tokio::test]
async fn a_button_toggles_the_lamp() -> TestResult {
    let text = r#"
- alias: "The button at the stairs switches the lamp"
  triggers:
    - trigger: state
      entity_id: binary_sensor.stairs_button
      to: on
  actions:
    - action: light.toggle
      target:
        entity_id: light.stairs
"#;
    let mut home = home_with(text, &["light.toggle"])?;
    let toggle = [Call {
        action: "light.toggle".into(),
        data: json!({"entity_id": ["light.stairs"]}),
    }];
    home.set("binary_sensor.stairs_button", "off")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("binary_sensor.stairs_button", "on")?;
    assert_eq!(home.calls().await, toggle);
    home.set("light.stairs", "on")?;
    home.set("binary_sensor.stairs_button", "off")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("binary_sensor.stairs_button", "on")?;
    assert_eq!(home.calls().await, toggle);
    let id = "The button at the stairs switches the lamp";
    let rule = home.engine.get(id).ok_or("the engine knows the rule")?;
    assert_eq!((rule.run_count, rule.error_count), (2, 0));
    Ok(())
}

#[tokio::test]
async fn an_action_gets_its_data() -> TestResult {
    let text = r#"
- triggers:
    - platform: state
      entity_id: [lock.garden, lock.bicycle_shed]
      from: locked
      to: unlocked
  conditions:
    - condition: numeric_state
      entity_id: sensor.daylight
      below: 40
    - "{{ is_state('light.steps', 'off') }}"
  action:
    service: light.turn_on
    target:
      entity_id: light.steps, light.shed
    data:
      brightness_pct: 35
      rgb_color: [240, 180, 90]
"#;
    let mut home = home_with(text, &["light.turn_on"])?;
    home.set("sensor.daylight", "7.5")?;
    home.set("light.steps", "off")?;
    home.set("lock.bicycle_shed", "locked")?;
    home.set("lock.bicycle_shed", "unlocked")?;
    assert_eq!(
        home.calls().await,
        [Call {
            action: "light.turn_on".into(),
            data: json!({
                "entity_id": ["light.steps", "light.shed"],
                "brightness_pct": 35,
                "rgb_color": [240, 180, 90],
            }),
        }]
    );
    // It is bright outside, then the light is on already.
    home.set("sensor.daylight", "900")?;
    home.set("lock.garden", "locked")?;
    home.set("lock.garden", "unlocked")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("sensor.daylight", "3")?;
    home.set("light.steps", "on")?;
    home.set("lock.garden", "locked")?;
    home.set("lock.garden", "unlocked")?;
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}

#[tokio::test]
async fn choose_takes_the_first_option_that_fits() -> TestResult {
    let text = r#"
- triggers:
    - trigger: state
      entity_id: select.evening
  actions:
    - choose:
        - conditions:
            - condition: state
              entity_id: select.evening
              state: [film, series]
          sequence:
            - action: cover.close_cover
        - conditions: "{{ is_state('select.evening', 'party') }}"
          sequence:
            - action: light.turn_on
              data: { effect: rainbow }
      default:
        - action: light.turn_off
"#;
    let mut home = home_with(
        text,
        &["cover.close_cover", "light.turn_on", "light.turn_off"],
    )?;
    for (scene, action) in [
        ("series", "cover.close_cover"),
        ("party", "light.turn_on"),
        ("night", "light.turn_off"),
        ("film", "cover.close_cover"),
    ] {
        home.set("select.evening", scene)?;
        assert_eq!(home.called().await, [action], "{scene}");
    }
    Ok(())
}

/// The trough of the hens is nearly empty: water runs into it for a while. The
/// float wobbles and says so again in the meantime, and the valve closes when
/// it would have closed anyway. The form is described at
/// <https://www.home-assistant.io/building-blocks/delay/>.
#[tokio::test(start_paused = true)]
async fn the_water_stops_after_a_while() -> TestResult {
    let text = r#"
- triggers:
    - trigger: state
      entity_id: binary_sensor.trough_float
      to: "off"
  actions:
    - action: valve.open_valve
      target: { entity_id: valve.trough }
    - delay:
        minutes: 7
        seconds: 30
    - action: valve.close_valve
      target: { entity_id: valve.trough }
"#;
    let mut home = home_with(text, &["valve.open_valve", "valve.close_valve"])?;
    let start = tokio::time::Instant::now();
    home.set("binary_sensor.trough_float", "off")?;
    assert_eq!(home.called().await, ["valve.open_valve"]);
    home.set("binary_sensor.trough_float", "on")?;
    home.set("binary_sensor.trough_float", "off")?;
    assert_eq!(home.called().await, NOTHING);
    let closed = home.next_call().await.ok_or("the valve closes")?;
    assert_eq!(closed.action, "valve.close_valve");
    let waited = start.elapsed().as_secs();
    assert!((450..=451).contains(&waited), "{waited} seconds");
    assert_eq!(home.called().await, NOTHING);
    Ok(())
}

/// A condition between the steps ends the block it stands in, and nothing
/// else. The form is described at
/// <https://www.home-assistant.io/building-blocks/condition/>.
#[tokio::test]
async fn a_condition_between_the_steps_stops_what_follows() -> TestResult {
    let text = r#"
- triggers:
    - trigger: event
      event_type: go
  actions:
    - action: test.first
    - sequence:
        - condition: state
          entity_id: light.a
          state: on
        - action: test.inside
    - action: test.between
    - "or":
        - "{{ is_state('light.a', 'on') }}"
        - "{{ is_state('light.b', 'on') }}"
    - action: test.last
"#;
    let mut home = home_with(
        text,
        &["test.first", "test.inside", "test.between", "test.last"],
    )?;
    home.send("go", json!({}));
    assert_eq!(home.called().await, ["test.first", "test.between"]);
    home.set("light.b", "on")?;
    home.send("go", json!({}));
    assert_eq!(
        home.called().await,
        ["test.first", "test.between", "test.last"]
    );
    home.set("light.a", "on")?;
    home.send("go", json!({}));
    assert_eq!(
        home.called().await,
        ["test.first", "test.inside", "test.between", "test.last"]
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_rule_waits_for_the_doorbell() -> TestResult {
    let text = r"
- triggers:
    - trigger: event
      event_type: gate_opened
      event_data: { side: street }
  actions:
    - wait_for_trigger:
        - trigger: event
          event_type: doorbell
      timeout: 60
      continue_on_timeout: false
    - repeat:
        count: 2
        sequence:
          - action: light.toggle
";
    let mut home = home_with(text, &["light.toggle"])?;
    home.send("gate_opened", json!({"side": "garden"}));
    home.send("doorbell", json!({}));
    assert_eq!(home.called().await, NOTHING, "the gate of the garden");
    home.send("gate_opened", json!({"side": "street", "by": "wind"}));
    assert_eq!(home.called().await, NOTHING, "nobody rang yet");
    home.send("doorbell", json!({}));
    // The home has its turn between the two.
    assert_eq!(home.called().await, ["light.toggle"]);
    assert_eq!(home.called().await, ["light.toggle"]);
    // Nobody rings: the rule stops, and is free for the next time.
    home.send("gate_opened", json!({"side": "street"}));
    assert_eq!(home.called().await, NOTHING);
    tokio::time::sleep(std::time::Duration::from_secs(61)).await;
    assert_eq!(home.called().await, NOTHING);
    home.send("gate_opened", json!({"side": "street"}));
    assert_eq!(home.called().await, NOTHING);
    home.send("doorbell", json!({}));
    assert_eq!(home.called().await.len(), 1);
    assert_eq!(home.called().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_number_and_a_template_start_a_rule_when_they_become_so() -> TestResult {
    let text = r#"
- triggers:
    - trigger: numeric_state
      entity_id: sensor.garden_air
      above: -2
    - trigger: template
      value_template: "{{ states('sensor.rain_barrel') | float(0) > 80 }}"
  actions:
    - action: notify.me
"#;
    let mut home = home_with(text, &["notify.me"])?;
    home.set("sensor.garden_air", "-6")?;
    home.set("sensor.rain_barrel", "45")?;
    assert_eq!(home.called().await, NOTHING);
    home.set("sensor.garden_air", "-1.5")?;
    home.set("sensor.garden_air", "-1")?;
    assert_eq!(home.called().await, ["notify.me"]);
    home.set("sensor.rain_barrel", "85")?;
    home.set("sensor.rain_barrel", "90")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}

#[tokio::test]
async fn a_rule_that_starts_turned_off_waits_to_be_turned_on() -> TestResult {
    let text = r"
- id: quiet
  initial_state: off
  triggers:
    - trigger: state
      entity_id: light.a
  actions:
    - action: notify.me
";
    let mut home = home_with(text, &["notify.me"])?;
    home.set("light.a", "on")?;
    assert_eq!(home.called().await, NOTHING);
    assert!(home.engine.enable("quiet"));
    home.set("light.a", "off")?;
    assert_eq!(home.called().await, ["notify.me"]);
    Ok(())
}
