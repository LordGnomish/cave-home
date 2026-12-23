// SPDX-License-Identifier: Apache-2.0
//! What the parts of a device are called, and which of them belong together.

use crate::TestResult;
use crate::device::{DIGITS, Device, Memory, at};
use crate::support::House;
use cave_home_matter::home::Language;
use cave_home_matter::tlv::Value;
use serde_json::json;

const PLUG: u32 = 0x010A;
const POSITION: u8 = 8;
const NUMBER: u8 = 7;

/// A word that says which one it is: the list it is from, its number there, and
/// a text.
fn tag(maker: Option<u16>, list: u8, word: u8, text: Option<&str>) -> Value {
    Value::structure([
        (0, Some(maker.map_or(Value::Null, Value::from))),
        (1, Some(Value::from(list))),
        (2, Some(Value::from(word))),
        (3, text.map(Value::from)),
    ])
}

fn strip(outlets: &[Vec<Value>]) -> TestResult<Memory> {
    let mut memory = Memory::new(0xFFF1, 0x8000)?;
    for (endpoint, tags) in (1..).zip(outlets) {
        memory = memory.with(
            endpoint,
            &[PLUG],
            [
                (6, 0, Value::Bool(true)),
                (0x1D, 4, Value::Array(tags.clone())),
            ],
        );
    }
    Ok(memory)
}

/// The names of all entities, in the order of their unique ids.
async fn names_in(language: Language, memory: Memory) -> TestResult<Vec<String>> {
    let house = House::speaking(language).await?;
    let _device = Device::start(memory, &house.network).await?;
    house.matter.add(DIGITS).await?;
    let mut all = house.home.entities().list();
    all.sort_by(|one, other| one.unique_id.cmp(&other.unique_id));
    let name = |id: &str| house.attribute(id, "friendly_name");
    let names = all.iter().map(|one| name(&one.entity_id));
    Ok(names
        .map(|name| name.as_str().unwrap_or_default().to_owned())
        .collect())
}

async fn names(memory: Memory) -> TestResult<Vec<String>> {
    names_in(Language::English, memory).await
}

#[tokio::test]
async fn the_outlets_of_a_strip_are_called_by_their_place() -> TestResult {
    let at_place = |word| tag(None, POSITION, word, None);
    let two = || strip(&[vec![at_place(0)], vec![at_place(1)]]);
    for (language, expected) in [
        (
            Language::English,
            ["Example Lamp Left", "Example Lamp Right"],
        ),
        (
            Language::German,
            ["Example Lamp links", "Example Lamp rechts"],
        ),
        (Language::Turkish, ["Example Lamp sol", "Example Lamp sağ"]),
    ] {
        assert_eq!(names_in(language, two()?).await?, expected);
    }
    let corners = strip(&[
        vec![at_place(2), at_place(0)],
        vec![at_place(4), at_place(2)],
        vec![at_place(4)],
        vec![at_place(3), at_place(1)],
    ])?;
    let expected = ["Top left", "Top middle", "Middle", "Bottom right"];
    let expected = expected.map(|place| format!("Example Lamp {place}"));
    assert_eq!(names(corners).await?, expected);
    let in_rows = |row: &str, column: &str| {
        vec![
            tag(None, POSITION, 5, Some(row)),
            tag(None, POSITION, 6, Some(column)),
        ]
    };
    let grid = strip(&[in_rows("1", "2"), in_rows("2", "2")])?;
    let expected = ["Row 1, column 2", "Row 2, column 2"];
    let expected = expected.map(|place| format!("Example Lamp {place}"));
    assert_eq!(names(grid).await?, expected);
    Ok(())
}

#[tokio::test]
async fn outlets_have_a_number_or_the_name_their_maker_gives_them() -> TestResult {
    let number = |word| vec![tag(None, NUMBER, word, None)];
    let expected = ["Example Lamp Channel 1", "Example Lamp Channel 2"];
    assert_eq!(names(strip(&[number(1), number(2)])?).await?, expected);
    let own = |text| vec![tag(Some(0xFFF1), 1, 1, Some(text))];
    let expected = ["Example Lamp USB", "Example Lamp Garden"];
    assert_eq!(names(strip(&[own("USB"), own("Garden")])?).await?, expected);
    // The place says more than the number.
    let both = |word| {
        vec![
            tag(None, NUMBER, word, None),
            tag(None, POSITION, word, None),
        ]
    };
    let expected = ["Example Lamp Left", "Example Lamp Right"];
    assert_eq!(names(strip(&[both(0), both(1)])?).await?, expected);
    Ok(())
}

/// All of them have a name that tells them apart, or none has.
#[tokio::test]
async fn names_that_do_not_tell_outlets_apart_are_no_names() -> TestResult {
    let number = |word| vec![tag(None, NUMBER, word, None)];
    let plain = ["Example Lamp Switch (1)", "Example Lamp Switch (2)"];
    let own = |text| vec![tag(Some(0xFFF1), 1, 1, Some(text))];
    for tags in [
        [number(1), number(1)],
        [number(1), vec![]],
        [number(1), number(31)],
        [own("USB"), own("usb")],
        [own("3"), number(3)],
        // Left and right at once is no place, and neither is a row without
        // a number.
        [
            vec![tag(None, POSITION, 0, None), tag(None, POSITION, 1, None)],
            vec![tag(None, POSITION, 0, None)],
        ],
        [
            vec![tag(None, POSITION, 5, None)],
            vec![tag(None, POSITION, 5, Some("2"))],
        ],
    ] {
        assert_eq!(names(strip(&tags)?).await?, plain, "{tags:?}");
    }
    Ok(())
}

/// A bridge has outlets of its own, and others behind it: it is no strip.
#[tokio::test]
async fn the_outlets_of_a_bridge_have_no_places() -> TestResult {
    let number = |word| vec![tag(None, NUMBER, word, None)];
    let bridge = strip(&[number(1), number(2)])?.with(9, &[0x000E], []);
    let expected = ["Example Lamp Switch (1)", "Example Lamp Switch (2)"];
    assert_eq!(names(bridge).await?, expected);
    Ok(())
}

/// The meter of an outlet says which one it measures.
#[tokio::test]
async fn a_meter_is_called_like_the_outlet_it_measures() -> TestResult {
    let number = |word| vec![tag(None, NUMBER, word, None)];
    let meter = |kind: u32, of: &[u16]| {
        [
            (0x90, 8, Value::Signed(1000)),
            (0x9C, 0xFFFC, Value::from(kind)),
            (
                0x9C,
                0,
                Value::Array(of.iter().copied().map(Value::from).collect()),
            ),
        ]
    };
    let memory = strip(&[number(1), number(2)])?
        .with(3, &[0x0510], meter(4, &[1]))
        .with(4, &[0x0510], meter(4, &[2]))
        .with(5, &[0x0510], meter(4, &[1, 2]))
        // It measures the whole tree, whatever it lists.
        .with(6, &[0x0510], meter(2, &[1]));
    assert_eq!(
        names(memory).await?,
        [
            "Example Lamp Channel 1",
            "Example Lamp Channel 2",
            "Example Lamp Channel 1 Power",
            "Example Lamp Channel 2 Power",
            "Example Lamp Power (5)",
            "Example Lamp Power (6)",
        ]
    );
    Ok(())
}

/// Some makers say what a part is called in a list of their own, and Home
/// Assistant knows which (`VENDOR_LABELING_LIST`).
#[tokio::test]
async fn a_part_is_called_as_its_maker_calls_it() -> TestResult {
    let label = |name: &str, text: &str| {
        let one = [(0, Some(Value::from(name))), (1, Some(Value::from(text)))];
        Value::Array(vec![Value::structure(one)])
    };
    let button = |list, labels| {
        [
            (0x3B, 1, Value::from(0_u8)),
            (0x3B, 0xFFFC, Value::from(0x02_u32)),
            (list, 0, labels),
        ]
    };
    let memory = |maker, product| -> TestResult<Memory> {
        Ok(Memory::new(maker, product)?
            .with(1, &[0x0F], button(0x40, label("Label", "Up")))
            .with(2, &[0x0F], button(0x41, label("label", " Down\0")))
            .with(3, &[0x0F], button(0x40, label("other", "Config"))))
    };
    let expected = ["(Up)", "(Down)", "(3)"];
    let expected = expected.map(|name| format!("Example Lamp Button {name}"));
    assert_eq!(names(memory(4961, 16)?).await?, expected);
    let expected = ["(1)", "(2)", "(3)"];
    let expected = expected.map(|name| format!("Example Lamp Button {name}"));
    assert_eq!(names(memory(4961, 4)?).await?, expected);

    // The outlets of older devices have only that.
    let outlets = |version: Option<u32>| -> TestResult<Memory> {
        let mut memory = Memory::new(4874, 105)?;
        for (endpoint, text) in [(1, "top"), (2, "Bottom")] {
            let is_on = (6, 0, Value::Bool(true));
            let labels = (0x40, 0, label("orientation", text));
            memory = memory.with(endpoint, &[PLUG], [is_on, labels]);
        }
        let version = version.map(|version| (at(0, 0x28, 21), Value::from(version)));
        memory.attributes.extend(version);
        Ok(memory)
    };
    let expected = ["Example Lamp Top", "Example Lamp Bottom"];
    assert_eq!(names(outlets(None)?).await?, expected);
    assert_eq!(names(outlets(Some(0x0102_0000))?).await?, expected);
    // One is a number and one is not, so they stay as the maker has them.
    let mut mixed = outlets(None)?;
    let labels = label("orientation", "2");
    mixed.attributes.insert(at(1, 0x40, 0), labels);
    let expected = ["Example Lamp 2", "Example Lamp Bottom"];
    assert_eq!(names(mixed).await?, expected);
    // From 1.3 on a device has to say it in the way of everybody.
    let expected = ["Example Lamp Switch (top)", "Example Lamp Switch (Bottom)"];
    assert_eq!(names(outlets(Some(0x0103_0000))?).await?, expected);
    Ok(())
}

/// The light of an air sensor is no outlet.
#[tokio::test]
async fn the_display_of_a_sensor_is_a_display() -> TestResult {
    let sensor = |product| {
        Ok::<_, crate::TestError>(Memory::new(4476, product)?.with(
            1,
            &[0x2C],
            [(6, 0, Value::Bool(true))],
        ))
    };
    let (house, _device) = House::with(sensor(12289)?).await?;
    let id = "switch.example_lamp_display";
    assert_eq!(house.entities(), [id]);
    assert_eq!(house.attribute(id, "device_class"), json!(null));
    let (house, _device) = House::with(sensor(12290)?).await?;
    let id = "switch.example_lamp";
    assert_eq!(house.attribute(id, "device_class"), json!("outlet"));
    Ok(())
}
