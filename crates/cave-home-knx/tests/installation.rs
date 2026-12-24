// SPDX-License-Identifier: Apache-2.0
//! `knx.yaml`: what is taken, and what a person is told about the rest.
#![cfg(feature = "runtime")]

use cave_home_knx::installation::{Installation, from_text};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The sentences about a text that cannot be used.
fn problems(text: &str) -> Vec<String> {
    let problems = from_text(text).err().unwrap_or_default();
    problems.iter().map(ToString::to_string).collect()
}

/// The sentences about a text that is used, and something in it is not.
fn notes(text: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    Ok(read(text)?.notes.iter().map(ToString::to_string).collect())
}

fn read(text: &str) -> Result<Installation, String> {
    from_text(text).map_err(|problems| format!("{problems:?}"))
}

/// Domain, name, unique id and line of everything in `text`.
fn things(text: &str) -> Result<Vec<(String, String, String, usize)>, String> {
    let installation = read(text)?;
    let things = installation.things().map(|thing| {
        (
            thing.domain.to_owned(),
            thing.name.to_owned(),
            thing.unique_id,
            thing.line,
        )
    });
    Ok(things.collect())
}

fn thing(domain: &str, name: &str, id: &str, line: usize) -> (String, String, String, usize) {
    (domain.to_owned(), name.to_owned(), id.to_owned(), line)
}

/// One of each, with every field that is taken.
const HOUSE: &str = r#"
knx:
  light:
    - name: "Kitchen"
      address: "1/0/9"
      state_address: ["1/1/9", "1/1/200"]
      brightness_address: "1/2/9"
      brightness_state_address: "1/3/9"
      color_address: "1/4/9"
      color_state_address: "1/5/9"
      color_temperature_address: "1/6/9"
      color_temperature_state_address: "1/7/9"
      color_temperature_mode: RELATIVE
      min_kelvin: 2550
      max_kelvin: 6200
      sync_state: every 5
  switch:
    name: Coffee machine
    address: 2561
    state_address: 1/515
    invert: no
    respond_to_read: true
    device_class: outlet
    sync_state: 30
  cover:
    - name: "Blind"
      move_long_address: "3/0/0"
      move_short_address: "3/1/0"
      stop_address: "3/4/0"
      position_address: "3/3/0"
      position_state_address: "3/2/0"
      angle_address: "3/5/0"
      angle_state_address: "3/6/0"
      travelling_time_down: 51
      travelling_time_up: 61.5
      invert_updown: false
      invert_position: false
      invert_angle: true
      device_class: shutter
      sync_state: expire 120
  climate:
    - name: "Bath"
      temperature_address: "6/2/1"
      target_temperature_address: "6/2/2"
      target_temperature_state_address: "6/2/3"
      setpoint_shift_address: "6/2/4"
      setpoint_shift_state_address: "6/2/5"
      setpoint_shift_mode: dpt6010
      setpoint_shift_min: -4
      setpoint_shift_max: 4
      temperature_step: 0.5
      operation_mode_address: "6/2/6"
      operation_mode_state_address: "6/2/7"
      operation_mode_comfort_address: "6/2/8"
      operation_mode_night_address: "6/2/9"
      operation_mode_standby_address: "6/2/10"
      operation_mode_frost_protection_address: "6/2/11"
      operation_modes: [comfort, "Night", "frost protection"]
      controller_status_address: "6/2/12"
      controller_status_state_address: "6/2/13"
      controller_mode_address: "6/2/14"
      controller_mode_state_address: "6/2/15"
      controller_modes: [Heat, dry, "Fan only", "off"]
      heat_cool_address: "6/2/16"
      heat_cool_state_address: "6/2/17"
      default_controller_mode: heat
      on_off_address: "6/2/18"
      on_off_state_address: "6/2/19"
      on_off_invert: false
      active_state_address: "6/2/20"
      command_value_state_address: "6/2/21"
      humidity_state_address: "6/2/22"
      min_temp: 7.0
      max_temp: 28
      sync_state: init
  sensor:
    - name: "Outside"
      state_address: "6/2/30"
      type: temperature
      sync_state: every 30
      device_class: temperature
      state_class: measurement
      unit_of_measurement: "°C"
    - name: "Wind"
      state_address: "6/2/31"
      type: 9.005
  binary_sensor:
    - name: "Window"
      state_address: "6/2/40"
      invert: true
      sync_state: false
      device_class: window
      reset_after: 1.5
  scene:
    - name: "Dinner"
      address: "8/7/8"
      scene_number: 23
"#;

#[test]
fn a_house_with_one_of_each() -> TestResult {
    assert_eq!(
        things(HOUSE)?,
        [
            thing("light", "Kitchen", "1/0/9", 4),
            thing("switch", "Coffee machine", "1/2/1", 18),
            thing("cover", "Blind", "3/0/0_3/3/0", 26),
            thing("climate", "Bath", "6/2/1_6/2/3_6/2/2_6/2/4", 42),
            thing("sensor", "Outside", "6/2/30", 77),
            thing("sensor", "Wind", "6/2/31", 84),
            thing("binary_sensor", "Window", "6/2/40", 88),
            thing("scene", "Dinner", "8/7/8_23", 95),
        ]
    );
    assert_eq!(notes(HOUSE)?, [""; 0]);
    Ok(())
}

/// Home Assistant writes `None` where an address is missing.
#[test]
fn ids_are_those_of_home_assistant() -> TestResult {
    let text = "
cover:
  - name: One
    move_long_address: 3/0/0
  - name: Two
    position_address: 3/3/0
climate:
  name: Three
  temperature_address: 6/2/1
  target_temperature_state_address: 6/2/3
";
    let ids: Vec<String> = things(text)?.into_iter().map(|(_, _, id, _)| id).collect();
    assert_eq!(ids, ["3/0/0_None", "None_3/3/0", "6/2/1_6/2/3_None_None"]);
    Ok(())
}

/// The file `knx: !include knx.yaml` names has no `knx:` in it.
#[test]
fn the_first_line_may_be_missing() -> TestResult {
    let with = "knx:\n  switch:\n    - {name: A, address: 1/1/1}\n";
    let without = "switch:\n  - {name: A, address: 1/1/1}\n";
    assert_eq!(things(with)?.len(), 1);
    assert_eq!(things(without)?.len(), 1);
    for nothing in [
        "",
        "# nothing yet\n",
        "knx:\n",
        "knx:\n  light:\n",
        "light: []\n",
    ] {
        assert_eq!(things(nothing)?, [], "{nothing}");
    }
    Ok(())
}

#[test]
fn slips_are_told_with_their_line() {
    let text = "
knx:
  light:
    - name: Kitchen
      adress: 1/0/9
      brightness_address: 1/8/9
    - address: 1/0/10
  swich:
    - name: Fan
  sensor:
    - name: Outside
      state_address: 6/2/30
      type: temprature
      sync_state: often
    - name: Cellar
      state_address: 6/2/31
  binary_sensor:
    - name: Door
      state_address: 6/2/32
      device_class: dor
      invert: perhaps
  scene:
    - name: Dinner
      address: 8/7/8
      scene_number: 65
";
    assert_eq!(
        problems(text),
        [
            "line 4, light \"Kitchen\": a light needs `address`",
            "line 5, light \"Kitchen\": `adress` is not a field of a light; did you mean `address`?",
            "line 6, light \"Kitchen\": `1/8/9` is not a group address; one looks like `1/2/3`, \
             up to `31/7/255`",
            "line 7, light 2: a light needs `name`",
            "line 8: `swich` is nothing that KNX has here; did you mean `switch`?",
            "line 13, sensor \"Outside\": `type` cannot be `temprature`; did you mean `temperature`?",
            "line 14, sensor \"Outside\": `sync_state` needs `true`, `false`, a number of minutes \
             from 2 to 1440, or `init`, `expire 60`, `every 60`, not `often`",
            "line 15, sensor \"Cellar\": a sensor needs `type`",
            "line 20, binary sensor \"Door\": `device_class` cannot be `dor`; did you mean `door`?",
            "line 21, binary sensor \"Door\": `invert` needs `true` or `false`, not `perhaps`",
            "line 25, scene \"Dinner\": `scene_number` needs a whole number from 1 to 64, not `65`",
        ]
    );
}

#[test]
fn addresses_that_are_none() {
    for (written, why) in [
        ("1/2/256", "`1/2/256` is not a group address"),
        ("32/0/0", "`32/0/0` is not a group address"),
        ("0/0/0", "`0/0/0` is not a group address"),
        ("0", "`0` is not a group address"),
        ("lamp", "`lamp` is not a group address"),
        ("1.1.5", "`1.1.5` is not a group address"),
        ("", "there is nothing behind `address`"),
        ("[]", "there is nothing in `address`"),
        ("{a: 1}", "`address` needs a group address, not fields"),
        (
            "[1/2/3, [1/2/4]]",
            "`address` needs a group address, not a list",
        ),
        (
            "i-lamp",
            "`i-lamp` is an address inside Home Assistant, which is not possible here yet",
        ),
    ] {
        let text = format!("switch:\n  - name: A\n    address: {written}\n");
        let problems = problems(&text);
        assert_eq!(problems.len(), 1, "{written}: {problems:?}");
        let expected = format!("line 3, switch \"A\": {why}");
        assert!(problems[0].starts_with(&expected), "{}", problems[0]);
    }
}

/// What takes commands is asked how it is, if there is an address for that. Whoever
/// does not want it leaves that address out.
#[test]
fn only_what_is_measured_need_not_be_asked() {
    for thing in [
        "light: {name: A, address: 1/1/1",
        "switch: {name: A, address: 1/1/1",
        "cover: {name: A, move_long_address: 1/1/1",
        "climate: {name: A, temperature_address: 1/1/1, target_temperature_state_address: 1/1/2",
    ] {
        for (written, is_fine) in [
            ("true", true),
            ("init", true),
            ("false", false),
            ("0", false),
        ] {
            let problems = problems(&format!("{thing}, sync_state: {written}}}\n"));
            assert_eq!(
                problems.is_empty(),
                is_fine,
                "{thing}, {written}: {problems:?}"
            );
            for problem in problems {
                let why = format!(
                    "`sync_state` needs `true`, a number of minutes from 2 to 1440, or `init`, \
                     `expire 60`, `every 60`, not `{written}`"
                );
                assert!(problem.ends_with(&why), "{problem}");
            }
        }
    }
}

/// Everything can be for the maintenance of the house, and only what can be changed
/// belongs to its settings.
#[test]
fn a_category_is_one_of_two() -> TestResult {
    let text = "
switch: {name: A, address: 1/1/1, entity_category: configuration}
sensor: {name: B, state_address: 1/1/2, type: energy, entity_category: config}
binary_sensor:
  - {name: C, state_address: 1/1/3, entity_category: config}
  - {name: D, state_address: 1/1/4, entity_category: diagnostic}
";
    assert_eq!(
        problems(text),
        [
            "line 2, switch \"A\": `entity_category` cannot be `configuration`; it can be \
             `config` or `diagnostic`",
            "line 3, sensor \"B\": `entity_category` cannot be `config`; it can be `diagnostic`",
            "line 5, binary sensor \"C\": `entity_category` cannot be `config`; it can be \
             `diagnostic`",
        ]
    );
    // Nothing in it is none.
    let none = "switch: {name: A, address: 1/1/1, entity_category: ''}\n";
    assert_eq!(notes(none)?, [""; 0]);
    Ok(())
}

#[test]
fn classes_that_home_assistant_has_had_since_2026() -> TestResult {
    let text = "
sensor: {name: Cellar, state_address: 1/1/1, type: 4byte_float, device_class: radon}
binary_sensor: {name: Window, state_address: 1/1/2, device_class: glass_break}
";
    assert_eq!(things(text)?.len(), 2);
    Ok(())
}

/// Two things of a kind with one address: Home Assistant would show one of
/// them.
#[test]
fn the_same_address_twice_is_a_slip() -> TestResult {
    let text = "
switch:
  - name: A
    address: 1/1/1
  - name: B
    address: 2305
light:
  - name: C
    address: 1/1/1
";
    assert_eq!(
        problems(text),
        [
            "line 5, switch \"B\": it has the same address as another switch, in line 3; the home \
             could not tell the two apart"
        ]
    );
    let one_line = "light: [{name: A, address: 1/1/1}, {name: B, address: 1/1/1}]\n";
    assert_eq!(
        problems(one_line),
        [
            "line 1, light \"B\": it has the same address as another light, in line 1; the home \
             could not tell the two apart"
        ]
    );
    let two_scenes = "
scene:
  - {name: A, address: 1/1/1, scene_number: 1}
  - {name: B, address: 1/1/1, scene_number: 2}
";
    assert_eq!(things(two_scenes)?.len(), 2);
    Ok(())
}

#[test]
fn what_belongs_together() {
    let cover = "cover:\n  - name: A\n    stop_address: 1/1/1\n";
    assert_eq!(
        problems(cover),
        ["line 2, cover \"A\": a cover needs `move_long_address` or `position_address`"]
    );
    let climate = "
climate:
  - name: A
    temperature_address: 1/1/1
    target_temperature_state_address: 1/1/2
    setpoint_shift_address: 1/1/3
  - name: B
    temperature_address: 1/1/4
";
    assert_eq!(
        problems(climate),
        [
            "line 3, thermostat \"A\": a thermostat needs `setpoint_shift_state_address`",
            "line 7, thermostat \"B\": a thermostat needs `target_temperature_state_address`",
        ]
    );
}

/// One way to say a color, and all that belongs to it.
#[test]
fn colors_that_do_not_fit_together() {
    let text = "
light:
  - name: Two
    address: 1/1/1
    color_address: 1/1/2
    rgbw_address: 1/1/3
  - name: Half
    address: 1/1/4
    hue_address: 1/1/5
  - name: Parts
    individual_colors:
      red: {brightness_address: 1/2/1}
      green: {address: 1/2/2, colour: 1}
  - name: White
    address: 1/1/6
    color_temperature_address: 1/1/7
    color_temperature_mode: warm
    min_kelvin: 0
  - name: Turned
    address: 1/1/8
    min_kelvin: 5000
    max_kelvin: 3000
  - name: Text
    individual_colors: red
  - {name: Rest, address: 1/1/9, brightness_address: 1/2/9, saturation_address: 1/1/10}
  - {name: Empty, address: 1/1/11, color_address: }
  - {name: Late, address: 1/1/12, min_kelvin: 6000}
";
    assert_eq!(
        problems(text),
        [
            "line 6, light \"Two\": a light has only one of `individual_colors`, `color_address`, \
             `rgbw_address`, `xyy_address` or `hue_address`",
            "line 7, light \"Half\": a light needs `saturation_address`",
            "line 7, light \"Half\": a light needs `brightness_address`",
            "line 12, light \"Parts\": a light needs `blue`",
            "line 13, light \"Parts\": a light needs `brightness_address`",
            "line 13, light \"Parts\": `colour` is not a field of a light",
            "line 17, light \"White\": `color_temperature_mode` cannot be `warm`; it can be \
             `absolute`, `absolute_float` or `relative`",
            "line 18, light \"White\": `min_kelvin` needs a whole number from 1 to 5999, not `0`",
            "line 22, light \"Turned\": `max_kelvin` needs a whole number from 5001 to 65535, not \
             `3000`",
            "line 24, light \"Text\": `individual_colors` needs fields, each with a colon, not \
             `red`",
            "line 25, light \"Rest\": a light needs `hue_address`",
            "line 26, light \"Empty\": there is nothing behind `color_address`",
            "line 27, light \"Late\": `min_kelvin` needs a whole number from 1 to 5999, not `6000`",
        ]
    );
}

#[test]
fn numbers_and_words_have_their_limits() {
    for (field, value, why) in [
        ("setpoint_shift_max", "33", "a whole number from 0 to 32"),
        ("setpoint_shift_min", "1", "a whole number from -32 to 0"),
        ("temperature_step", "2.1", "a number from 0 to 2"),
        ("min_temp", "warm", "a number"),
        ("max_temp", ".inf", "a number"),
    ] {
        let text = format!(
            "climate:\n  name: A\n  temperature_address: 1/1/1\n  \
             target_temperature_state_address: 1/1/2\n  {field}: {value}\n"
        );
        let expected = format!("line 5, thermostat \"A\": `{field}` needs {why}, not `{value}`");
        assert_eq!(problems(&text), [expected]);
    }
    let modes = "
climate:
  name: A
  temperature_address: 1/1/1
  target_temperature_state_address: 1/1/2
  operation_modes: [comfort, cosy]
  controller_modes: heat
  default_controller_mode: warm
";
    assert_eq!(
        problems(modes),
        [
            "line 6, thermostat \"A\": `operation_modes` cannot be `cosy`; it can be `auto`, \
             `comfort`, `standby`, `economy` or `building_protection`",
            "line 8, thermostat \"A\": `default_controller_mode` cannot be `warm`; it can be \
             `off`, `heat`, `cool`, `heat_cool`, `auto`, `dry` or `fan_only`",
        ]
    );
    let times = "cover:\n  name: A\n  move_long_address: 1/1/1\n  travelling_time_up: -3\n";
    assert_eq!(
        problems(times),
        ["line 4, cover \"A\": `travelling_time_up` needs a number that is not below 0, not `-3`"]
    );
}

/// Home Assistant tells them apart if one of them has an id of its own. A home here
/// cannot do that yet, so the first one is in it, and the rest of the house.
#[test]
fn the_same_address_twice_with_an_id() -> TestResult {
    for (first, second) in [
        ("unique_id: a", "unique_id: b"),
        ("unique_id: a", "invert: no"),
    ] {
        for (one, other) in [(first, second), (second, first)] {
            let text = format!(
                "switch:\n  - {{name: A, address: 1/1/1, {one}}}\n  \
                 - {{name: B, address: 1/1/1, {other}}}\n  - {{name: C, address: 1/1/2}}\n"
            );
            let names: Vec<String> = things(&text)?.into_iter().map(|thing| thing.1).collect();
            assert_eq!(names, ["A", "C"], "{text}");
            let expected = "line 3, switch \"B\": it has the same address as another switch, in \
                            line 2, and `unique_id` is not possible yet; it is not in the home";
            assert!(notes(&text)?.iter().any(|note| note == expected), "{text}");
        }
    }
    Ok(())
}

/// A thing that has no name of its own is called like its device.
#[test]
fn a_device_has_a_name() -> TestResult {
    let text = "
light:
  - {address: 1/1/1, device: {id: lamp, name: Lamp in the hall}}
  - {name: Kitchen, address: 1/1/2, device: {id: lamp, name: Another lamp}}
";
    let names: Vec<String> = things(text)?.into_iter().map(|thing| thing.1).collect();
    assert_eq!(names, ["Lamp in the hall", "Kitchen"]);
    let nameless = "light: {address: 1/1/1, device: {id: lamp}}\n";
    assert_eq!(
        problems(nameless),
        ["line 1, light 1: a light needs `name`"]
    );
    Ok(())
}

/// What Home Assistant can do and a home here cannot do yet is said, and the
/// rest of the house works.
#[test]
fn what_cannot_be_done_yet_is_said() -> TestResult {
    let text = "
knx:
  light:
    - name: Ceiling
      address: 1/1/1
      entity_category: config
      unique_id: ceiling
      default_entity_id: light.ceiling
      device:
        id: lamp
        name: Lamp
  fan:
    - name: Bath
      address: 1/1/4
  expose:
    - type: time
      address: 0/0/1
  climate:
    - name: Office
      temperature_address: 6/2/1
      target_temperature_state_address: 6/2/3
      fan_speed_address: 6/2/4
  sensor:
    - name: Meter
      state_address: 6/2/5
      type: energy
      always_callback: true
  binary_sensor:
    - name: Button
      state_address: 6/2/6
      ignore_internal_state: true
      context_timeout: 2
";
    assert_eq!(
        notes(text)?,
        [
            "line 6, light \"Ceiling\": `entity_category` changes nothing here",
            "line 7, light \"Ceiling\": `unique_id` is not possible yet; the light works without \
             it",
            "line 8, light \"Ceiling\": `default_entity_id` is not possible yet; the light works \
             without it",
            "line 9, light \"Ceiling\": `device` is not possible yet; the light works without it",
            "line 12: `fan` is not possible yet; nothing of it is in the home",
            "line 15: `expose` is not possible yet; nothing of it is in the home",
            "line 22, thermostat \"Office\": `fan_speed_address` is not possible yet; the \
             thermostat works without it",
            "line 27, sensor \"Meter\": `always_callback` is not possible yet; the sensor works \
             without it",
            "line 31, binary sensor \"Button\": `ignore_internal_state` is not possible yet; the \
             binary sensor works without it",
            "line 32, binary sensor \"Button\": `context_timeout` is not possible yet; the binary \
             sensor works without it",
        ]
    );
    let names: Vec<String> = things(text)?
        .into_iter()
        .map(|(_, name, _, _)| name)
        .collect();
    assert_eq!(names, ["Ceiling", "Office", "Meter", "Button"]);
    // What is switched off is not missed.
    let off = "sensor: {name: A, state_address: 1/1/1, type: energy, always_callback: false}\n";
    assert_eq!(notes(off)?, [""; 0]);
    Ok(())
}

/// The address of the interface is a setting of the hub.
#[test]
fn older_files_have_the_connection_in_them() -> TestResult {
    let text = "knx:\n  tunneling:\n    host: 192.0.2.20\n  switch: {name: A, address: 1/1/1}\n";
    assert_eq!(
        notes(text)?,
        [
            "line 2: `tunneling` changes nothing here: the address of the KNX interface is a \
             setting of the hub"
        ]
    );
    assert_eq!(things(text)?.len(), 1);
    Ok(())
}

#[test]
fn text_that_is_no_yaml_is_told_once() {
    for (text, line) in [
        ("switch:\n\t- name: A\n", 2),
        ("switch:\n  - name: \"A\n    address: 1/1/1\n", 2),
        ("switch:\n  - name: A\n   address: 1/1/1\n", 3),
        ("switch: [\n", 1),
        ("switch:\n  - *lamp\n", 2),
        ("switch:\n  - &lamp {name: A, address: 1/1/1}\n", 2),
        ("switch: !include switches.yaml\n", 1),
        ("switch: {}\n---\nlight: {}\n", 2),
        ("switch:\n  - name: A\n    name: B\n    address: 1/1/1\n", 3),
        ("- light\n", 1),
        ("light\n", 1),
        ("light:\n  - lamp\n", 2),
        ("light: lamp\n", 1),
    ] {
        let problems = problems(text);
        assert_eq!(problems.len(), 1, "{text}: {problems:?}");
        let place = format!("line {line}");
        assert!(problems[0].starts_with(&place), "{text}: {}", problems[0]);
    }
}

/// A text nobody has written by hand cannot take the hub's time or memory.
#[test]
fn endless_texts_are_not_read() {
    let deep = "[".repeat(100_000);
    assert_eq!(problems(&deep).len(), 1);
    let long = "a".repeat(5 * 1024 * 1024);
    assert_eq!(problems(&long).len(), 1);
    let many = "switch:\n".to_owned() + &"  - {}\n".repeat(20_000);
    assert_eq!(problems(&many).len(), 1000);
}

#[test]
fn messages_are_short_and_on_one_line() {
    let name = "very long ".repeat(50);
    let text = format!("switch:\n  - name: \"{name}\\n\"\n    address: \"{name}\"\n");
    for problem in problems(&text) {
        assert!(!problem.contains('\n') && problem.len() < 300, "{problem}");
    }
}
