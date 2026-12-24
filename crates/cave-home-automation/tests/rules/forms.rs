// SPDX-License-Identifier: Apache-2.0
//! The documented forms of a rule that a home here can run, each with the
//! page that describes it; the examples are our own. A part of a rule stands
//! in a rule that is as short as possible.

use cave_home_automation::automation::AutomationConfig;
use cave_home_automation::rules::{Problem, RuleFile, from_text};
use serde_json::{Value, json};

use crate::support::TestResult;

/// The rules of `text`; what is wrong with it is the error of the test.
pub fn read(text: &str) -> Result<RuleFile, String> {
    from_text(text).map_err(|problems| {
        let lines: Vec<String> = problems.iter().map(Problem::to_string).collect();
        lines.join("\n")
    })
}

/// The only rule of `text`, in the form the engine writes.
pub fn read_one(text: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let mut rules = read(text)?.rules;
    let rule = rules.pop().ok_or("there is no rule")?;
    if !rules.is_empty() {
        return Err("there is more than one rule".into());
    }
    Ok(serde_json::to_value(rule.config)?)
}

/// `text`, each line `spaces` further in.
pub fn further_in(text: &str, spaces: usize) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|line| format!("{}{line}\n", " ".repeat(spaces)))
        .collect();
    lines.concat()
}

/// The triggers of a rule whose `triggers` are `text`.
pub fn triggers(text: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let text = format!(
        "- triggers:\n{}  actions:\n    - action: light.turn_on\n",
        further_in(text, 4)
    );
    Ok(read_one(&text)?["triggers"].clone())
}

/// The conditions of a rule whose `conditions` are `text`.
pub fn conditions(text: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let text = format!(
        "- triggers:\n    - trigger: state\n      entity_id: light.a\n  conditions:\n{}  \
         actions:\n    - action: light.turn_on\n",
        further_in(text, 4)
    );
    Ok(read_one(&text)?["conditions"].clone())
}

/// The actions of a rule whose `actions` are `text`.
pub fn actions(text: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let text = format!(
        "- triggers:\n    - trigger: state\n      entity_id: light.a\n  actions:\n{}",
        further_in(text, 4)
    );
    Ok(read_one(&text)?["actions"].clone())
}

fn becomes(entity_id: &str, to: &str) -> Value {
    json!({"platform": "state", "entity_id": entity_id, "from": null, "to": to})
}

fn is(entity_id: &str, state: &str) -> Value {
    json!({"condition": "state", "entity_id": entity_id, "state": state})
}

fn calls(domain: &str, service: &str, data: &Value) -> Value {
    json!({"action": "service", "domain": domain, "service": service, "data": data})
}

/// A whole rule with a remark above it. The form is described at
/// <https://www.home-assistant.io/docs/automation/yaml/>.
#[test]
fn a_whole_rule() -> TestResult {
    let file = read(
        r#"
# The extractors have to run before the first cut.
- triggers:
    - trigger: state
      entity_id: sensor.machines_running
      from: "0"
  actions:
    - action: fan.turn_on
      target:
        entity_id: all
  alias: "Clean air in the workshop"
"#,
    )?;
    let rule = file.rules.first().ok_or("one rule")?;
    assert_eq!(
        rule.config.alias.as_deref(),
        Some("Clean air in the workshop")
    );
    assert_eq!(rule.line, 3);
    assert!(rule.config.enabled);
    assert_eq!(file.notes.len(), 0);
    let config = serde_json::to_value(&rule.config)?;
    assert_eq!(
        config["triggers"],
        json!([{"platform": "state", "entity_id": "sensor.machines_running",
                "from": "0", "to": null}])
    );
    assert_eq!(config["conditions"], json!([]));
    assert_eq!(
        config["actions"],
        json!([calls("fan", "turn_on", &json!({"entity_id": "all"}))])
    );
    Ok(())
}

/// Several entities in a trigger and in a condition, and a rule with an `id`,
/// with both sides of a change and both limits of a number. The forms are
/// described on the same page.
#[test]
fn entities_in_a_list_and_a_rule_with_an_id() -> TestResult {
    assert_eq!(
        triggers(
            r#"
- trigger: state
  to: "spinning"
  entity_id:
    - sensor.washing_machine
    - sensor.tumble_dryer
    - sensor.honey_extractor
"#
        )?,
        json!([
            becomes("sensor.washing_machine", "spinning"),
            becomes("sensor.tumble_dryer", "spinning"),
            becomes("sensor.honey_extractor", "spinning")
        ])
    );
    assert_eq!(
        conditions(
            r#"
# There is a draught already.
- condition: state
  match: any
  state: "open"
  entity_id:
    - cover.skylight
    # The cat has a door of its own.
    - cover.cat_flap
    - cover.attic_hatch
"#
        )?,
        json!([{"condition": "or", "conditions": [
            is("cover.skylight", "open"),
            is("cover.cat_flap", "open"),
            is("cover.attic_hatch", "open"),
        ]}])
    );
    let config = read_one(
        r#"
- alias: "Dry air for the cellar"
  id: dry_cellar
  triggers:
    - trigger: state
      entity_id: cover.cellar_hatch
      from: opening
      to: ajar  # as far as it goes
  conditions:
    - condition: numeric_state
      entity_id: sensor.cellar_humidity
      below: 95
      above: 62
  actions:
    - action: fan.turn_on
    - delay: 900
"#,
    )?;
    assert_eq!(
        config,
        json!({
            "id": "dry_cellar",
            "alias": "Dry air for the cellar",
            "triggers": [{"platform": "state", "entity_id": "cover.cellar_hatch",
                          "from": "opening", "to": "ajar"}],
            "conditions": [{"condition": "numeric_state", "entity_id": "sensor.cellar_humidity",
                            "above": 62.0, "below": 95.0}],
            "actions": [calls("fan", "turn_on", &json!({})),
                        {"action": "delay", "milliseconds": 900_000}],
            "enabled": true,
        })
    );
    Ok(())
}

/// The form is described at <https://www.home-assistant.io/triggers/state/>.
#[test]
fn a_state_changes() -> TestResult {
    assert_eq!(
        triggers("- trigger: state\n  entity_id: lock.bicycle_shed\n  to: \"jammed\"\n")?,
        json!([becomes("lock.bicycle_shed", "jammed")])
    );
    let config = read_one(
        r#"
- alias: "The hens are in"
  triggers:
    - trigger: state
      entity_id: cover.hen_house
      to: "shut"
  actions:
    - action: text.set_value
      data:
        value: "Good night, hens."
      target:
        entity_id: [text.stairs_display, text.study_display]
"#,
    )?;
    assert_eq!(
        config["actions"],
        json!([calls(
            "text",
            "set_value",
            &json!({"entity_id": ["text.stairs_display", "text.study_display"],
                    "value": "Good night, hens."})
        )])
    );
    Ok(())
}

/// The forms are described at
/// <https://www.home-assistant.io/triggers/numeric_state/> and
/// <https://www.home-assistant.io/triggers/event/>.
#[test]
fn a_number_crosses_a_limit_and_an_event_comes() -> TestResult {
    assert_eq!(
        triggers("- trigger: numeric_state\n  entity_id: sensor.garden_air\n  above: -3")?,
        json!([{"platform": "numeric_state", "entity_id": "sensor.garden_air",
                "above": -3.0, "below": null}])
    );
    assert_eq!(
        triggers("- trigger: event\n  event_type: hens_counted\n")?,
        json!([{"platform": "event", "event_type": "hens_counted", "event_data": null}])
    );
    // In the data of an event `entity_id` is a field like any other.
    assert_eq!(
        triggers(
            "- trigger: event\n  event_type: knob_turned\n  event_data:\n    notches: 3\n    \
             pressed: false\n    entity_id: sensor.stairs_knob\n"
        )?,
        json!([{"platform": "event", "event_type": "knob_turned", "event_data":
                {"notches": 3, "pressed": false, "entity_id": "sensor.stairs_knob"}}])
    );
    Ok(())
}

/// The forms are described at <https://www.home-assistant.io/triggers/template/>
/// and <https://www.home-assistant.io/conditions/template/>.
#[test]
fn a_template_is_asked() -> TestResult {
    let wet = "{{ is_state('binary_sensor.rain', 'on') and is_state('cover.skylight', 'open') }}";
    assert_eq!(
        triggers(&format!(
            "- trigger: template\n  value_template: \"{wet}\"\n"
        ))?,
        json!([{"platform": "template", "value_template": wet}])
    );
    // `>` makes one line of several, with an end of a line behind the last.
    assert_eq!(
        conditions(
            r"
- condition: template
  value_template: >
    {{ state_attr('water_heater.boiler', 'litres')
    | float(0) < 40 }}
"
        )?,
        json!([{"condition": "template", "value_template":
                "{{ state_attr('water_heater.boiler', 'litres') | float(0) < 40 }}\n"}])
    );
    // A template alone is a condition as well.
    assert_eq!(
        conditions(&format!("- \"{wet}\"\n"))?,
        json!([{"condition": "template", "value_template": wet}])
    );
    Ok(())
}

/// The forms are described at <https://www.home-assistant.io/conditions/state/>,
/// <https://www.home-assistant.io/conditions/numeric_state/>,
/// <https://www.home-assistant.io/conditions/and/> and
/// <https://www.home-assistant.io/conditions/not/>.
#[test]
fn conditions_are_combined() -> TestResult {
    let busy = json!([{"condition": "state", "entity_id": "sensor.washing_machine",
                       "state": ["rinsing", "draining", "spinning"]}]);
    assert_eq!(
        conditions(
            r#"
- condition: state
  entity_id: sensor.washing_machine
  state:
    - "rinsing"
    - "draining"
    - "spinning"
"#
        )?,
        busy
    );
    let over = |entity_id: &str, above: f64| {
        json!({"condition": "numeric_state", "entity_id": entity_id,
               "above": above, "below": null})
    };
    assert_eq!(
        conditions(
            r"
- condition: numeric_state
  above: 8.5
  entity_id:
    - sensor.wind_roof
    - sensor.wind_garden
"
        )?,
        json!([{"condition": "and", "conditions": [
            over("sensor.wind_roof", 8.5),
            over("sensor.wind_garden", 8.5),
        ]}])
    );
    let dark = "{{ states('sensor.daylight') | float(0) < 5 }}";
    let expected = json!([{"condition": "and", "conditions": [
        over("sensor.machines_running", 0.0),
        {"condition": "template", "value_template": dark},
        is("lock.workshop", "unlocked"),
    ]}]);
    let longer = format!(
        r#"
- condition: and
  conditions:
    - condition: numeric_state
      entity_id: sensor.machines_running
      above: 0
    - "{dark}"
    - condition: state
      entity_id: lock.workshop
      state: unlocked
"#
    );
    assert_eq!(conditions(&longer)?, expected);
    let shorter = longer.replace("- condition: and\n  conditions:", "- and:");
    assert_eq!(conditions(&shorter)?, expected);
    assert_eq!(
        conditions(
            r#"
- not:
    - or:
        - condition: state
          entity_id: binary_sensor.rain
          state: "on"
        - condition: state
          entity_id: valve.garden
          state: "open"
    - condition: state
      entity_id: cover.greenhouse_roof
      state: "shut"
"#
        )?,
        json!([{"condition": "not", "conditions": [
            {"condition": "or", "conditions": [
                is("binary_sensor.rain", "on"),
                is("valve.garden", "open"),
            ]},
            is("cover.greenhouse_roof", "shut"),
        ]}])
    );
    Ok(())
}

/// The form is described at
/// <https://www.home-assistant.io/docs/automation/action/>.
#[test]
fn an_action_has_a_target_and_options() -> TestResult {
    assert_eq!(
        actions(
            r"
- action: remote.send_command
  target:
    entity_id: remote.attic
  data:
    command:
      - 12
      - 7
      - 7
    num_repeats: 2
"
        )?,
        json!([calls(
            "remote",
            "send_command",
            &json!({"entity_id": ["remote.attic"], "command": [12, 7, 7], "num_repeats": 2})
        )])
    );
    Ok(())
}

/// One room or several, by their ids, alone and together with an entity. The
/// word `none` is no room, and there is no word for all of them: `all` is for
/// entities, and here it is a room of that name (`ENTITY_SERVICE_FIELDS` in
/// `helpers/config_validation.py`). In a file of Home Assistant a room stands
/// in the target (<https://www.home-assistant.io/docs/scripts/perform-actions/>),
/// and the data end up in the same place (`async_prepare_call_from_config` in
/// `helpers/service.py`).
#[test]
fn an_action_can_be_for_a_room() -> TestResult {
    let both = json!({"area_id": ["cellar"], "entity_id": ["light.ramp"]});
    for (aim, data) in [
        (
            "target: { area_id: cellar }",
            json!({"area_id": ["cellar"]}),
        ),
        ("data: { area_id: cellar }", json!({"area_id": ["cellar"]})),
        (
            "target: { area_id: [shed, cellar, shed] }",
            json!({"area_id": ["shed", "cellar"]}),
        ),
        (
            "target: { area_id: cellar, entity_id: light.ramp }",
            both.clone(),
        ),
        ("target: { area_id: cellar }\n  entity_id: light.ramp", both),
        ("target: { area_id: none }", json!({"area_id": "none"})),
        ("target: { area_id: all }", json!({"area_id": ["all"]})),
        ("target: { area_id: [all] }", json!({"area_id": ["all"]})),
        (
            "target: { area_id: none, entity_id: ALL }",
            json!({"area_id": "none", "entity_id": "all"}),
        ),
    ] {
        assert_eq!(
            actions(&format!("- action: light.turn_off\n  {aim}\n"))?,
            json!([calls("light", "turn_off", &data)]),
            "{aim}"
        );
    }
    Ok(())
}

/// The forms are described at
/// <https://www.home-assistant.io/docs/automation/durations/> and
/// <https://www.home-assistant.io/building-blocks/delay/>.
#[test]
fn every_way_to_write_a_duration() -> TestResult {
    for (text, milliseconds) in [
        ("240", 240_000_u64),
        ("7", 7_000),
        ("2.5", 2_500),
        ("\"00:02:10\"", 130_000),
        ("00:02:10", 130_000),
        ("\"03:20\"", 12_000_000),
        ("\"04:00\"", 14_400_000),
        ("2:45:00", 9_900_000),
        ("\"00:00:03.5\"", 3_500),
        ("\n    minutes: 8\n    seconds: 20", 500_000),
        ("\n    minutes: 3", 180_000),
        (
            "{ days: 2, hours: 3, minutes: 4, seconds: 5, milliseconds: 6 }",
            183_845_006,
        ),
        ("{ minutes: 0.25 }", 15_000),
        ("0", 0),
    ] {
        assert_eq!(
            actions(&format!("- delay: {text}\n"))?,
            json!([{"action": "delay", "milliseconds": milliseconds}]),
            "{text}"
        );
    }
    Ok(())
}

/// The form is described at
/// <https://www.home-assistant.io/building-blocks/choose/>.
#[test]
fn one_of_several_things_is_done() -> TestResult {
    let hotter = json!({"entity_id": ["water_heater.boiler"], "temperature": 58,
                        "operation_mode": "eco"});
    assert_eq!(
        actions(
            r#"
- choose:
    - conditions:
        - condition: state
          entity_id: sensor.tariff
          state: "high"
      sequence:
        - action: water_heater.turn_off
        - delay: 20
    - conditions:
        - condition: state
          entity_id: sensor.tariff
          state: "low"
      sequence:
        - action: water_heater.set_temperature
          data:
            operation_mode: eco
            temperature: 58
          target:
            entity_id: water_heater.boiler
"#
        )?,
        json!([{
            "action": "choose",
            "choose": [
                {
                    "conditions": [is("sensor.tariff", "high")],
                    "sequence": [calls("water_heater", "turn_off", &json!({})),
                                 {"action": "delay", "milliseconds": 20_000}],
                },
                {
                    "conditions": [is("sensor.tariff", "low")],
                    "sequence": [calls("water_heater", "set_temperature", &hotter)],
                },
            ],
            "default": [],
        }])
    );
    Ok(())
}

/// The forms are described at <https://www.home-assistant.io/building-blocks/if/>
/// and <https://www.home-assistant.io/building-blocks/condition/>.
#[test]
fn steps_that_depend_on_a_condition() -> TestResult {
    let text = r#"
- if:
    - condition: state
      alias: "The cat is out"
      entity_id: sensor.cat
      state: "garden"
  then:
    - alias: "It has to come in again"
      action: lock.unlock
    - delay: 90
  else:
    - action: text.set_value
      data:
        value: "The cat sleeps on the boiler."
    - action: lock.lock
"#;
    assert_eq!(
        actions(text)?,
        json!([{
            "action": "if",
            "if": is("sensor.cat", "garden"),
            "then": [calls("lock", "unlock", &json!({})),
                     {"action": "delay", "milliseconds": 90_000}],
            "otherwise": [calls("text", "set_value",
                                &json!({"value": "The cat sleeps on the boiler."})),
                          calls("lock", "lock", &json!({}))],
        }])
    );
    // What stands below the condition is done only if it is met.
    let text = r#"
- action: valve.open_valve
- condition:
    - condition: numeric_state
      entity_id: sensor.garden_air
      above: 4
    - "{{ is_state('binary_sensor.rain', 'off') }}"
    - condition: state
      entity_id: binary_sensor.barrel_float
      state: "on"
  alias: "Neither in a frost nor in the rain nor without water"
- action: switch.turn_on
- action: valve.close_valve
"#;
    assert_eq!(
        actions(text)?,
        json!([calls("valve", "open_valve", &json!({})), {
            "action": "if",
            "if": {"condition": "and", "conditions": [
                {"condition": "numeric_state", "entity_id": "sensor.garden_air",
                 "above": 4.0, "below": null},
                {"condition": "template",
                 "value_template": "{{ is_state('binary_sensor.rain', 'off') }}"},
                is("binary_sensor.barrel_float", "on"),
            ]},
            "then": [calls("switch", "turn_on", &json!({})),
                     calls("valve", "close_valve", &json!({}))],
            "otherwise": [],
        }])
    );
    Ok(())
}

/// The forms are described at
/// <https://www.home-assistant.io/building-blocks/wait_for_trigger/>,
/// <https://www.home-assistant.io/building-blocks/sequence/> and
/// <https://www.home-assistant.io/docs/scripts/> (`count`).
#[test]
fn waiting_repeating_and_grouping() -> TestResult {
    assert_eq!(
        actions(
            r"
- continue_on_timeout: false
  timeout:
    hours: 1
    seconds: 30
  wait_for_trigger:
    - trigger: event
      event_type: parcel_scanned
      event_data:
        shelf: 4
"
        )?,
        json!([{
            "action": "wait_for_trigger",
            "trigger": {"platform": "event", "event_type": "parcel_scanned",
                        "event_data": {"shelf": 4}},
            "timeout_ms": 3_630_000,
        }])
    );
    let kettle = calls(
        "switch",
        "turn_on",
        &json!({"entity_id": ["switch.kettle"]}),
    );
    let ready = calls("tts", "speak", &json!({"message": "The tea has drawn."}));
    let pause = |milliseconds: u64| json!({"action": "delay", "milliseconds": milliseconds});
    assert_eq!(
        actions(
            r#"
- alias: "Tea"
  sequence:
    - action: switch.turn_on
      target:
        entity_id: switch.kettle
    - delay:
        minutes: 4
    - action: tts.speak
      data:
        message: "The tea has drawn."
- repeat:
    sequence:
      - action: light.toggle
      - delay: 3
    count: 6
"#
        )?,
        json!([kettle, pause(240_000), ready, {
            "action": "repeat",
            "count": 6,
            "sequence": [calls("light", "toggle", &json!({})), pause(3_000)],
        }])
    );
    Ok(())
}

/// The same rule in the older and in today's names is the same rule. The names
/// are described at <https://www.home-assistant.io/docs/automation/yaml/>.
#[test]
fn the_older_names_mean_the_same() -> TestResult {
    let newer = r#"
- id: "1800000000001"
  alias: Pantry
  triggers:
    - trigger: state
      entity_id: binary_sensor.pantry_door
      to: "on"
  conditions:
    - condition: state
      entity_id: light.pantry
      state: "off"
  actions:
    - action: light.turn_on
      target:
        entity_id: light.pantry
"#;
    let older = newer
        .replace("  triggers:", "  trigger:")
        .replace("- trigger: state", "- platform: state")
        .replace("  conditions:", "  condition:")
        .replace("  actions:", "  action:")
        .replace("- action: light", "- service: light");
    assert!(older.contains("platform") && older.contains("service"));
    assert_eq!(read_one(newer)?, read_one(&older)?);
    // One thing needs no list, a list of entities may stand in one line, and
    // the entities stood next to the service or among its data before
    // `target` came.
    for step in [
        "    service: light.turn_on\n    entity_id: light.pantry\n",
        "    service: light.turn_on\n    data:\n      entity_id: light.pantry\n",
        "    action: light.turn_on\n    target:\n      entity_id: [light.pantry]\n",
        "    action: light.turn_on\n    target: { entity_id: Light.Pantry }\n",
    ] {
        let short = format!(
            "- id: '1800000000001'\n  alias: Pantry\n  trigger:\n    platform: state\n    \
             entity_id: binary_sensor.pantry_door\n    to: 'on'\n  condition:\n    condition: state\n    \
             entity_id: light.pantry\n    state: 'off'\n  action:\n{step}"
        );
        assert_eq!(read_one(newer)?, read_one(&short)?, "{step}");
    }
    assert_eq!(
        triggers("trigger: state\nentity_id: light.a, light.b\nto: \"on\"\n")?,
        json!([becomes("light.a", "on"), becomes("light.b", "on")])
    );
    Ok(())
}

/// YAML 1.1 reads `on` and `off` as yes and no, which is described at
/// <https://www.home-assistant.io/docs/configuration/yaml/>. Whoever writes
/// them as a state means the state.
#[test]
fn on_and_off_without_quotes_are_states() -> TestResult {
    for (word, state) in [
        ("on", "on"),
        ("off", "off"),
        ("On", "on"),
        ("OFF", "off"),
        ("'on'", "on"),
        ("'ON'", "ON"),
        ("ajar", "ajar"),
        ("0", "0"),
        ("21.50", "21.50"),
        ("\"yes\"", "yes"),
        ("'true'", "true"),
    ] {
        assert_eq!(
            triggers(&format!(
                "- trigger: state\n  entity_id: light.a\n  to: {word}\n"
            ))?,
            json!([becomes("light.a", state)]),
            "{word}"
        );
        assert_eq!(
            conditions(&format!(
                "- condition: state\n  entity_id: light.a\n  state: [{word}, idle]\n"
            ))?,
            json!([{"condition": "state", "entity_id": "light.a", "state": [state, "idle"]}]),
            "{word}"
        );
    }
    Ok(())
}

/// `from` and `to` with several states each are one trigger for every pair.
#[test]
fn several_states_on_both_sides() -> TestResult {
    let pair = |from: &str, to: &str| json!({"platform": "state", "entity_id": "cover.awning", "from": from, "to": to});
    assert_eq!(
        triggers(
            "- trigger: state\n  entity_id: cover.awning\n  from: [shut, closing]\n  to: [open, \
             opening]\n"
        )?,
        json!([
            pair("shut", "open"),
            pair("shut", "opening"),
            pair("closing", "open"),
            pair("closing", "opening"),
        ])
    );
    assert_eq!(
        triggers("- trigger: event\n  event_type: [ring, knock]\n")?,
        json!([
            {"platform": "event", "event_type": "ring", "event_data": null},
            {"platform": "event", "event_type": "knock", "event_data": null},
        ])
    );
    // A list inside the list is described at
    // <https://www.home-assistant.io/docs/automation/trigger/>.
    assert_eq!(
        triggers(
            "- trigger: event\n  event_type: ring\n- triggers:\n    - trigger: event\n      \
             event_type: knock\n"
        )?,
        triggers("- trigger: event\n  event_type: [ring, knock]\n")?
    );
    Ok(())
}

/// A part with `enabled: false` is left out, whatever it says, and
/// `initial_state: false` turns a whole rule off. The forms are described at
/// <https://www.home-assistant.io/docs/automation/trigger/> and
/// <https://www.home-assistant.io/docs/automation/yaml/>.
#[test]
fn a_part_that_is_turned_off_is_left_out() -> TestResult {
    let config = read_one(
        r#"
- alias: Mostly off
  initial_state: false
  triggers:
    - enabled: false
      trigger: sun
      event: sunrise
    - trigger: state
      entity_id: light.a
  conditions:
    - condition: time
      before: "06:40"
      enabled: false
    - or:
        - condition: state
          entity_id: light.a
          state: on
        - enabled: false
          condition: zone
  actions:
    - action: light.turn_on
      alias: "Just a little light"
      enabled: true
    - delay: soon
      enabled: "off"
    - sequence:
        - stop: "Nobody gets this far"
      enabled: false
"#,
    )?;
    assert_eq!(config["enabled"], json!(false));
    assert_eq!(config["triggers"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        config["conditions"],
        json!([{"condition": "or", "conditions": [is("light.a", "on")]}])
    );
    assert_eq!(
        config["actions"],
        json!([calls("light", "turn_on", &json!({}))])
    );
    Ok(())
}

/// Values in `data` keep their kind; a text stays a text.
#[test]
fn the_data_of_an_action_arrives_as_written() -> TestResult {
    assert_eq!(
        actions(
            r#"
- action: media_player.play_media
  data:
    volume: 0.5
    half: .5
    below: -3
    large: 18446744073709551615
    shuffle: true
    repeat: False
    nothing:
    tilde: ~
    code: "0123"
    word: "on"
    start: 7:30
    day: 2026-12-23
    address: 192.0.2.1
    extra: { title: "Now: playing", list: [a, 1, null] }
    lines: |
      first
      second
"#
        )?,
        json!([calls(
            "media_player",
            "play_media",
            &json!({
                "volume": 0.5, "half": 0.5, "below": -3, "large": u64::MAX, "shuffle": true,
                "repeat": false, "nothing": null, "tilde": null, "code": "0123", "word": "on",
                "start": "7:30", "day": "2026-12-23", "address": "192.0.2.1",
                "extra": {"title": "Now: playing", "list": ["a", 1, null]},
                "lines": "first\nsecond\n",
            })
        )])
    );
    Ok(())
}

/// Five minutes or five hours is a question only where a duration stands. The
/// quotes answer it, as in Home Assistant, and so does a third part.
#[test]
fn the_duration_of_an_action_arrives_as_written() -> TestResult {
    for (duration, expected) in [
        ("\"5:00\"", json!("5:00")),
        ("05:00", json!("05:00")),
        ("0:05:00", json!("0:05:00")),
        ("5:00:00", json!("5:00:00")),
        ("300", json!(300)),
        ("{ minutes: 5 }", json!({"minutes": 5})),
        ("", json!(null)),
    ] {
        let step = format!("- action: timer.start\n  data:\n    duration: {duration}\n");
        let expected = json!([calls("timer", "start", &json!({ "duration": expected }))]);
        assert_eq!(actions(&step)?, expected, "{duration}");
    }
    Ok(())
}

/// A block that is marked with `&` can be repeated with `*`.
#[test]
fn a_block_can_be_repeated() -> TestResult {
    let file = read(
        r"
- alias: One
  triggers: &gate
    - trigger: state
      entity_id: &what cover.garden_gate
  actions: &light
    - action: light.turn_on
- alias: Two
  triggers: *gate
  conditions:
    - condition: state
      entity_id: *what
      state: shut
  actions: *light
",
    )?;
    let configs: Vec<&AutomationConfig> = file.rules.iter().map(|rule| &rule.config).collect();
    let [one, two] = configs.as_slice() else {
        return Err("two rules".into());
    };
    let (one, two) = (serde_json::to_value(one)?, serde_json::to_value(two)?);
    assert_eq!(one["triggers"], two["triggers"]);
    assert_eq!(one["actions"], two["actions"]);
    assert_eq!(two["conditions"], json!([is("cover.garden_gate", "shut")]));
    Ok(())
}

/// Every rule has an id of its own: the one it is given, or its alias, or its
/// place in the file.
#[test]
fn a_rule_without_an_id_gets_one() -> TestResult {
    let rest = "  triggers:\n    - trigger: state\n      entity_id: light.a\n  actions:\n    - \
                action: light.turn_on\n";
    let heads = [
        "- alias: Akşam Lambaları\n",
        "- description: neither\n",
        "- alias: Akşam Lambaları\n",
        "- id: rule 5\n",
        "- description: ''\n",
        "- alias: Akşam Lambaları (2)\n  id: 7\n",
    ];
    let rules: Vec<String> = heads.iter().map(|head| format!("{head}{rest}")).collect();
    let file = read(&rules.concat())?;
    let ids: Vec<&str> = file.rules.iter().map(|r| r.config.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "Akşam Lambaları",
            "rule 2",
            "Akşam Lambaları (2)",
            "rule 5",
            "rule 5 (2)",
            "7"
        ]
    );
    let descriptions: Vec<Option<&str>> = file
        .rules
        .iter()
        .map(|r| r.description.as_deref())
        .collect();
    assert_eq!(
        descriptions,
        [None, Some("neither"), None, None, None, None]
    );
    // Many of the same are no more work than many different ones.
    let same = format!("- alias: Lamp\n{rest}").repeat(8_000);
    let file = read(&same)?;
    let last = file.rules.last().map(|rule| rule.config.id.as_str());
    assert_eq!(last, Some("Lamp (8000)"));
    Ok(())
}

/// A file from another computer: a mark at its beginning, and lines that end
/// in two characters.
#[test]
fn a_file_from_windows_is_the_same_file() -> TestResult {
    let text = "- alias: A\n  triggers:\n    - trigger: state\n      entity_id: light.a\n  \
                actions:\n    - delay: 6\n    - action: light.turn_on\n      data:\n        \
                text: |\n          one\n          two\n";
    let other = format!("\u{feff}{}", text.replace('\n', "\r\n"));
    assert_eq!(read_one(text)?, read_one(&other)?);
    assert_eq!(
        read(&other.replace("delay", "dely")).err().as_deref(),
        Some("line 6, rule \"A\": `dely` is not a field of a step; did you mean `delay`?")
    );
    Ok(())
}

/// An empty file is a home without rules.
#[test]
fn no_text_is_no_rules() -> TestResult {
    for text in [
        "",
        "\n\n",
        "# later\n",
        "[]\n",
        "---\n",
        "\u{feff}",
        "---\n...\n",
    ] {
        let file = read(text)?;
        assert!(file.rules.is_empty() && file.notes.is_empty(), "{text:?}");
    }
    Ok(())
}
