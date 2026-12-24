// SPDX-License-Identifier: Apache-2.0
//! What is wrong with a group, in the words for whoever has written it.

use crate::support::read;

fn is_told(text: &str, expected: &[&str]) {
    let told = read(text).err().unwrap_or_default();
    let told: Vec<&str> = told
        .iter()
        .map(|line| line.trim_start_matches("configuration.yaml, "))
        .collect();
    assert_eq!(told, expected, "{text}");
}

#[test]
fn what_is_wrong_is_said_with_its_line() {
    is_told(
        "group:\n  family:\n    entitis: person.ada\n",
        &["line 3: `entitis` is not a field of a group; did you mean `entities`?"],
    );
    is_told(
        "group: [light.a]\n",
        &["line 1: below `group:` belong names, each with a colon"],
    );
    is_told(
        "group:\n  a: {entities: [lamp]}\n  A: {entities: [light.b]}\n",
        &[
            "line 2: `entities` needs names such as `light.hall`, not `lamp`",
            "line 3: there is a group `a` already",
        ],
    );
    is_told(
        "light:\n  - platform: group\n    entities: [light.a, switch.b]\n",
        &["line 3: `entities` needs names such as `light.hall`, not `switch.b`"],
    );
    is_told(
        "light:\n  - platform: group\n",
        &["line 2: a group of lights needs `entities`"],
    );
    is_told(
        "sensor:\n  - platform: group\n    type: mode\n    entities: [sensor.a]\n",
        &[
            "line 3: `type` cannot be `mode`; it can be `min`, `max`, `mean`, `median`, `last`, \
             `first_available`, `range`, `stdev`, `sum` or `product`",
        ],
    );
    is_told(
        "sensor: {platform: group, type: sum, entities: sensor.a, device_class: power, \
         unit_of_measurement: h}\n",
        &["line 1: `unit_of_measurement` needs a unit that goes with its `device_class`, not `h`"],
    );
    is_told(
        "switch:\n  - {platform: group, unique_id: x, entities: []}\n  - {platform: group, \
         unique_id: x, entities: []}\n",
        &["line 3: there is another one with the `unique_id` `x` already"],
    );
    is_told(
        "notify:\n  - platform: group\n    name: All\n    services: [{action: a b}]\n",
        &["line 4: `action` needs the name of an action such as `ada`, not `a b`"],
    );
}

#[test]
fn groups_have_the_ids_of_their_names() -> Result<(), Vec<String>> {
    let text = "\
group: {Down stairs: {entities: light.a}}
light:
  - {platform: group, name: Living Room, entities: light.a}
  - {platform: group, entities: light.a}
  - {platform: hue}
sensor: {platform: group, type: max, entities: [sensor.a, number.b]}
";
    let config = read(text)?;
    let ids = [
        "group.down_stairs",
        "light.living_room",
        "light.light_group",
        "sensor.sensor_group_max",
    ];
    assert_eq!(config.ids(), ids);
    Ok(())
}

#[test]
fn a_group_in_itself_is_a_mistake() {
    is_told(
        "\
group:
  a: {entities: [group.b, light.x]}
  b: {entities: [group.c]}
  c: {entities: [group.a]}
  d: {entities: [group.a]}
  e: {entities: [group.e]}
  f: {entities: [light.x]}
",
        &[
            "line 2: `group.a` is in itself, perhaps through another group",
            "line 3: `group.b` is in itself, perhaps through another group",
            "line 4: `group.c` is in itself, perhaps through another group",
            "line 6: `group.e` is in itself, perhaps through another group",
        ],
    );
}

/// It would write to itself for ever.
#[test]
fn a_message_that_comes_back_to_its_group_is_a_mistake() {
    is_told(
        "\
notify:
  - {platform: group, name: Ada, services: [{action: ada}, {action: tablet}]}
  - {platform: group, name: One, services: [{action: two}]}
  - {platform: group, name: Two, services: [{service: notify.three}]}
  - {platform: group, name: Three, services: [{action: tablet}, {action: one}]}
  - {platform: group, name: Four, services: [{action: one}]}
",
        &[
            "line 2: `notify.ada` writes to itself, perhaps through another group",
            "line 5: `notify.three` writes to itself, perhaps through another group",
        ],
    );
}
