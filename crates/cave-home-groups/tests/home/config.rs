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
    is_told(
        "\
light:
  - {platform: group, name: One, entities: [light.two, light.x]}
  - {platform: group, name: Two, entities: [light.one]}
  - {platform: group, name: Three, entities: [light.one]}
",
        &[
            "line 2: `light.one` is in itself, perhaps through another group",
            "line 3: `light.two` is in itself, perhaps through another group",
        ],
    );
}

/// The lamp in the kitchen is called like the group, which gets another id.
#[test]
fn a_group_with_the_name_of_a_lamp_is_not_that_lamp() -> Result<(), Vec<String>> {
    let config = read(
        "\
light:
  - {platform: group, name: Kitchen, entities: [light.kitchen, light.downstairs]}
  - {platform: group, name: Downstairs, entities: [light.kitchen, light.hall]}
",
    )?;
    assert_eq!(config.ids(), ["light.kitchen_2", "light.downstairs"]);
    Ok(())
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

/// `count` groups in one another, each written by `one` with its number and what
/// is in it: another one, or `innermost`.
fn in_a_row(count: usize, innermost: &str, one: impl Fn(usize, &str) -> String) -> Vec<String> {
    let mut inner = innermost.to_owned();
    let mut lines = Vec::new();
    for number in 1..=count {
        lines.push(one(number, &inner));
        inner = format!("l_{number}");
    }
    lines
}

/// Whatever is in a group is asked and looked at through all that are in it. So
/// there is an end to that, which no household comes near, and it is said once,
/// at the first group that is too much.
#[test]
fn twenty_groups_can_be_in_one_another_and_no_more() -> Result<(), Vec<String>> {
    let old = |count| {
        let one = |number: usize, inner: &str| match number {
            1 => format!("  l_1: {{entities: {inner}}}\n"),
            _ => format!("  l_{number}: {{entities: [light.b, group.{inner}]}}\n"),
        };
        format!("group:\n{}", in_a_row(count, "light.a", one).concat())
    };
    // The outermost one stands first here.
    let lights = |count| {
        let one = |number: usize, inner: &str| {
            let domain = if number == 1 { "" } else { "light." };
            format!("  - {{platform: group, name: L {number}, entities: {domain}{inner}}}\n")
        };
        let mut lines = in_a_row(count, "light.a", one);
        lines.reverse();
        format!("light:\n{}", lines.concat())
    };
    let messages = |count| {
        let one = |number: usize, inner: &str| {
            format!("  - {{platform: group, name: l_{number}, services: [{{action: {inner}}}]}}\n")
        };
        format!("notify:\n{}", in_a_row(count, "ada", one).concat())
    };
    for text in [old(20), lights(20), messages(20)] {
        read(&text)?;
    }
    let told = |line: usize, id: &str| {
        format!(
            "line {line}: `{id}` is the outermost of more than 20 groups in one another; a home \
             takes 20 at most"
        )
    };
    for count in [21, 22, 1500] {
        is_told(&old(count), &[&told(22, "group.l_21")]);
        is_told(&lights(count), &[&told(count - 19, "light.l_21")]);
        is_told(&messages(count), &[&told(22, "notify.l_21")]);
    }
    Ok(())
}

/// A lamp in the old form in one that is not: what is in the other sections counts.
#[test]
fn groups_of_several_sections_are_in_one_another() {
    let lamps = (1..=12).map(|number| {
        let inner = if number == 1 {
            "a".to_owned()
        } else {
            format!("l_{}", number - 1)
        };
        format!("  - {{platform: group, name: L {number}, entities: light.{inner}}}\n")
    });
    let old = (13..=30).map(|number| {
        let inner = if number == 13 { "light" } else { "group" };
        format!("  l_{number}: {{entities: {inner}.l_{}}}\n", number - 1)
    });
    let text = format!(
        "light:\n{}group:\n{}",
        lamps.collect::<String>(),
        old.collect::<String>()
    );
    is_told(
        &text,
        &[
            "line 23: `group.l_21` is the outermost of more than 20 groups in one another; a home \
           takes 20 at most",
        ],
    );
}
