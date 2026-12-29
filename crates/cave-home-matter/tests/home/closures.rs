// SPDX-License-Identifier: Apache-2.0
//! Garage doors, gates, roof windows and blinds that say so in the way that
//! came with Matter 1.5: one endpoint for the whole and one for each direction
//! it moves in.

use crate::TestResult;
use crate::device::{Device, Memory, NO_ANSWER, at};
use crate::support::House;
use cave_home_matter::tlv::Value;
use serde_json::json;

const CLOSURE: u32 = 0x0104;
const PANEL: u32 = 0x0105;
const ID: &str = "cover.example_lamp";

/// A position, and whether it is latched.
fn place(position: u16, latch: Option<bool>) -> Value {
    Value::structure([
        (0, Some(Value::from(position))),
        (1, latch.map(Value::Bool)),
    ])
}

/// What it is: the numbers of a list of words and of a word in it.
fn tags(tags: &[(u8, u8)]) -> Value {
    let one = |(list, word): &(u8, u8)| {
        Value::structure([
            (0, Some(Value::Null)),
            (1, Some(Value::from(*list))),
            (2, Some(Value::from(*word))),
        ])
    };
    Value::Array(tags.iter().map(one).collect())
}

/// Something that opens as a whole, and is at `position` now.
fn closure(position: Value, features: u32, words: &[(u8, u8)]) -> TestResult<Memory> {
    Ok(Memory::new(0xFFF1, 0x8000)?.with(
        1,
        &[0x0230],
        [
            (0x1D, 4, tags(words)),
            (CLOSURE, 1, Value::from(0_u8)),
            (CLOSURE, 3, position.clone()),
            (CLOSURE, 4, position),
            (CLOSURE, 5, Value::from(3_u8)),
            (CLOSURE, 0xFFFC, Value::from(features)),
        ],
    ))
}

/// With one more part of it, which moves in the direction `word`.
fn with_panel(
    memory: Memory,
    endpoint: u16,
    word: u8,
    more: impl IntoIterator<Item = (u32, u32, Value)>,
) -> Memory {
    let mut memory = memory.with(endpoint, &[0x0231], [(0x1D, 4, tags(&[(69, word)]))]);
    memory.attributes.extend(
        more.into_iter()
            .map(|(cluster, attribute, value)| (at(endpoint, cluster, attribute), value)),
    );
    if let Some(Value::Array(parts)) = memory.attributes.get_mut(&at(1, 0x1D, 3)) {
        parts.push(Value::from(endpoint));
    }
    memory
}

fn panel(position: u16) -> [(u32, u32, Value); 3] {
    [
        (PANEL, 0, place(position, Some(false))),
        (PANEL, 1, place(position, Some(false))),
        (PANEL, 0xFFFC, Value::from(1_u32)),
    ]
}

/// Where, what, the position and the latch.
type Told = (u16, u32, u32, Option<u16>, Option<bool>);

/// The last thing the device was told.
fn last(device: &Device) -> Option<Told> {
    let (command, fields) = device.heard().pop()?;
    Some((
        command.endpoint,
        command.cluster,
        command.command,
        fields.get(0).and_then(Value::number),
        fields.get(1).and_then(Value::truth),
    ))
}

async fn call(house: &House, service: &str) -> TestResult {
    let data = json!({"entity_id": ID});
    house.call(&format!("cover.{service}"), data).await
}

#[tokio::test]
async fn a_garage_door_opens_and_closes() -> TestResult {
    let (house, door) = House::with(closure(place(0, None), 1, &[(68, 5)])?).await?;
    assert_eq!(house.entities(), [ID]);
    assert_eq!(house.state(ID).as_deref(), Some("closed"));
    assert_eq!(house.attribute(ID, "device_class"), json!("garage"));
    assert_eq!(house.attribute(ID, "supported_features"), json!(11));
    assert_eq!(house.attribute(ID, "is_closed"), json!(true));
    assert_eq!(house.attribute(ID, "open_tilt_position"), json!(null));
    assert_eq!(house.attribute(ID, "friendly_name"), json!("Example Lamp"));
    let has = house.home.entities().get(ID).ok_or("no door")?.unique_id;
    assert!(has.ends_with("-1-MatterClosure-260-3"), "{has}");
    // It is closed, and nothing has to be done for that.
    call(&house, "close_cover").await?;
    assert_eq!(last(&door), None);
    call(&house, "open_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 1, Some(1), None)));

    door.set(at(1, CLOSURE, 4), place(1, None)).await;
    door.set(at(1, CLOSURE, 1), Value::from(1_u8)).await;
    house.is(ID, "opening").await?;
    call(&house, "stop_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 0, None, None)));
    door.set(at(1, CLOSURE, 3), place(2, None)).await;
    door.set(at(1, CLOSURE, 1), Value::from(0_u8)).await;
    house.is(ID, "open").await?;
    assert_eq!(house.attribute(ID, "is_closed"), json!(false));
    call(&house, "close_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 1, Some(0), None)));
    // It waits for a moment, and is on its way all the same.
    door.set(at(1, CLOSURE, 4), place(0, None)).await;
    door.set(at(1, CLOSURE, 1), Value::from(2_u8)).await;
    house.is(ID, "closing").await?;
    // Nobody knows where it is.
    door.set(at(1, CLOSURE, 1), Value::from(3_u8)).await;
    door.set(at(1, CLOSURE, 3), Value::Null).await;
    house.is(ID, "unknown").await?;
    assert_eq!(house.attribute(ID, "is_closed"), json!(null));
    Ok(())
}

/// What kind of thing it is, in the words of Home Assistant.
#[tokio::test]
async fn a_closure_says_what_it_is() -> TestResult {
    let own = Value::Array(vec![Value::structure([
        (0, Some(Value::from(0xFFF1_u16))),
        (1, Some(Value::from(68_u8))),
        (2, Some(Value::from(5_u8))),
    ])]);
    for (words, class) in [
        (tags(&[(68, 1)]), json!("window")),
        (tags(&[(68, 4)]), json!("gate")),
        (tags(&[(68, 6)]), json!("door")),
        // The more exact word counts, wherever it is.
        (tags(&[(68, 1), (70, 0)]), json!("blind")),
        (tags(&[(70, 1)]), json!("awning")),
        (tags(&[(70, 2)]), json!("shutter")),
        (tags(&[(70, 3)]), json!("blind")),
        (tags(&[(70, 4)]), json!("curtain")),
        (tags(&[(68, 2)]), json!(null)),
        // A word of its maker is none that anybody knows.
        (own, json!(null)),
    ] {
        let mut memory = closure(place(0, None), 1, &[])?;
        memory.attributes.insert(at(1, 0x1D, 4), words.clone());
        let (house, _device) = House::with(memory).await?;
        assert_eq!(house.attribute(ID, "device_class"), class, "{words:?}");
    }
    // One that has only a latch does not open.
    let (house, _device) = House::with(closure(place(0, None), 2, &[(68, 6)])?).await?;
    assert_eq!(house.entities().len(), 0);
    Ok(())
}

#[tokio::test]
async fn a_blind_with_a_part_for_its_height_is_moved_to_a_place() -> TestResult {
    let blind = closure(place(2, None), 1, &[(68, 0), (70, 2)])?;
    let (house, blind) = House::with(with_panel(blind, 2, 0, panel(2500))).await?;
    assert_eq!(house.entities(), [ID]);
    assert_eq!(house.state(ID).as_deref(), Some("open"));
    assert_eq!(house.attribute(ID, "current_position"), json!(75));
    assert_eq!(house.attribute(ID, "supported_features"), json!(15));
    let data = json!({"entity_id": ID, "position": 30});
    house.call("cover.set_cover_position", data).await?;
    assert_eq!(last(&blind), Some((2, PANEL, 0, Some(7000), None)));
    // Where it goes is what its part says.
    blind.set(at(1, CLOSURE, 4), Value::Null).await;
    blind.set(at(2, PANEL, 1), place(7000, Some(false))).await;
    blind.set(at(1, CLOSURE, 1), Value::from(1_u8)).await;
    house.is(ID, "closing").await?;
    blind.set(at(2, PANEL, 1), place(1000, Some(false))).await;
    house.is(ID, "opening").await?;
    blind.set(at(2, PANEL, 0), place(1000, Some(false))).await;
    house
        .until(|house| house.attribute(ID, "current_position") == json!(90))
        .await?;
    // It is there, and has not said yet that it stands still.
    house.is(ID, "open").await?;
    assert_eq!(house.attribute(ID, "current_tilt_position"), json!(null));
    Ok(())
}

/// The slats of a blind are open when they lie flat, and closed on both sides.
#[tokio::test]
async fn slats_are_open_in_the_middle() -> TestResult {
    let slats = |position| {
        panel(position).into_iter().take(2).chain([
            (PANEL, 0xFFFC, Value::from(0x85_u32)),
            (PANEL, 10, Value::from(0_u8)),
            (PANEL, 4, Value::from(1_u8)),
            (
                PANEL,
                5,
                Value::structure([(0, Some(Value::Signed(-90))), (1, Some(Value::Signed(90)))]),
            ),
        ])
    };
    let whole = || closure(place(2, None), 1, &[(70, 3)]);
    for (position, shown, sent) in [(2500, 50, 4000), (7500, 50, 6000), (5000, 100, 4000)] {
        let blind = with_panel(whole()?, 2, 1, slats(position));
        let (house, blind) = House::with(blind).await?;
        let tilt = house.attribute(ID, "current_tilt_position");
        assert_eq!(tilt, json!(shown), "{position}");
        assert_eq!(house.attribute(ID, "supported_features"), json!(139));
        assert_eq!(house.attribute(ID, "open_tilt_position"), json!(100));
        assert_eq!(house.attribute(ID, "closed_tilt_positions"), json!([0]));
        let data = json!({"entity_id": ID, "tilt_position": 80});
        house.call("cover.set_cover_tilt_position", data).await?;
        assert_eq!(last(&blind), Some((2, PANEL, 0, Some(sent), None)));
    }
    // They turn from one side to the other, and open more and more on the way.
    let blind = with_panel(whole()?, 2, 1, slats(9000));
    let (house, blind) = House::with(blind).await?;
    blind.set(at(1, CLOSURE, 4), Value::Null).await;
    blind.set(at(2, PANEL, 1), place(6000, Some(false))).await;
    blind.set(at(1, CLOSURE, 1), Value::from(1_u8)).await;
    house.is(ID, "opening").await?;
    let tilt = |house: &House| house.attribute(ID, "current_tilt_position");
    house.until(|house| tilt(house) == json!(20)).await?;
    // With another range, in another unit, or if something else than slats lets
    // the light through, it is closed at one end.
    let range = |least| {
        Value::structure([
            (0, Some(Value::Signed(least))),
            (1, Some(Value::Signed(90))),
        ])
    };
    for (attribute, other, own) in [
        (5, range(0), range(-90)),
        (4, Value::from(0_u8), Value::from(1_u8)),
        (10, Value::from(1_u8), Value::from(0_u8)),
    ] {
        blind.set(at(2, PANEL, attribute), other).await;
        house.until(|house| tilt(house) == json!(10)).await?;
        blind.set(at(2, PANEL, attribute), own).await;
        house.until(|house| tilt(house) == json!(20)).await?;
    }
    Ok(())
}

/// The first part for a direction counts, and one that does not say where it
/// is, or not in which direction it moves, is none.
#[tokio::test]
async fn a_part_has_to_say_what_it_does() -> TestResult {
    let mut gate = closure(place(1, None), 1, &[(68, 4)])?;
    let only_latch = [
        (PANEL, 0, place(0, None)),
        (PANEL, 0xFFFC, Value::from(2_u32)),
    ];
    gate = with_panel(gate, 2, 2, only_latch);
    gate = with_panel(gate, 3, 9, panel(1000));
    gate = with_panel(gate, 4, 2, panel(2000));
    gate = with_panel(gate, 5, 3, panel(3000));
    let (house, gate) = House::with(gate).await?;
    assert_eq!(house.attribute(ID, "current_position"), json!(80));
    let data = json!({"entity_id": ID, "position": 80});
    house.call("cover.set_cover_position", data).await?;
    assert_eq!(last(&gate), Some((4, PANEL, 0, Some(2000), None)));
    let data = json!({"entity_id": ID, "tilt_position": 80});
    let tilted = house.call("cover.set_cover_tilt_position", data).await;
    assert!(tilted.is_err());
    Ok(())
}

/// What is latched is unlatched first, if that can be done from afar.
#[tokio::test]
async fn a_latched_door_is_unlatched_to_move() -> TestResult {
    let (house, door) = House::with(closure(place(0, Some(true)), 3, &[(68, 6)])?).await?;
    call(&house, "open_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 1, Some(1), Some(false))));
    // It was about to open. To stay closed it only has to stop.
    door.set(at(1, CLOSURE, 4), place(1, Some(false))).await;
    door.set(at(1, CLOSURE, 1), Value::from(2_u8)).await;
    house.is(ID, "opening").await?;
    call(&house, "close_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 0, None, None)));

    // One without a latch can be told to stay where it is.
    let (house, door) = House::with(closure(place(0, None), 1, &[(68, 6)])?).await?;
    door.set(at(1, CLOSURE, 4), place(1, None)).await;
    door.set(at(1, CLOSURE, 1), Value::from(2_u8)).await;
    house.is(ID, "opening").await?;
    call(&house, "close_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 1, Some(0), None)));

    // One that is there at once cannot be stopped.
    let (house, door) = House::with(closure(place(0, Some(true)), 7, &[(68, 6)])?).await?;
    assert_eq!(house.attribute(ID, "supported_features"), json!(3));
    door.set(at(1, CLOSURE, 1), Value::from(2_u8)).await;
    door.set(at(1, CLOSURE, 4), place(1, Some(false))).await;
    house.is(ID, "opening").await?;
    call(&house, "close_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 1, Some(0), Some(false))));

    // Somebody has to go there.
    let mut memory = closure(place(0, Some(true)), 3, &[(68, 6)])?;
    let by_hand = Value::from(1_u8);
    memory.attributes.insert(at(1, CLOSURE, 5), by_hand);
    let (house, door) = House::with(memory).await?;
    call(&house, "open_cover").await?;
    assert_eq!(last(&door), Some((1, CLOSURE, 1, Some(1), None)));

    // The same for a part of it.
    let latched = [
        (PANEL, 0, place(10_000, Some(true))),
        (PANEL, 0xFFFC, Value::from(3_u32)),
        (PANEL, 11, Value::from(2_u8)),
    ];
    let gate = with_panel(closure(place(0, None), 1, &[(68, 4)])?, 2, 2, latched);
    let (house, gate) = House::with(gate).await?;
    for (position, latch) in [(40, Some(false)), (0, None)] {
        let data = json!({"entity_id": ID, "position": position});
        house.call("cover.set_cover_position", data).await?;
        let sent = Some((100 - position) * 100);
        assert_eq!(last(&gate), Some((2, PANEL, 0, sent, latch)));
    }
    Ok(())
}

/// As for a lock: a garage door that opens when nobody thinks of it any more is
/// worse than one that stays closed.
#[tokio::test]
async fn an_order_for_a_garage_door_is_for_now() -> TestResult {
    let (house, door) = House::with(closure(place(0, None), 1, &[(68, 5)])?).await?;
    door.refuse(CLOSURE, 1, NO_ANSWER);
    let begin = std::time::Instant::now();
    assert!(call(&house, "open_cover").await.is_err());
    let took = begin.elapsed();
    assert!(took < std::time::Duration::from_secs(15), "{took:?}");
    Ok(())
}

/// Without a part that says more, it opens when it was closed, and the other
/// way round.
#[tokio::test]
async fn a_gate_that_opens_for_a_person_opens() -> TestResult {
    for (now, state) in [(0, "opening"), (1, "closing"), (2, "open")] {
        for goal in [2, 3, 4] {
            let mut gate = closure(place(now, None), 1, &[(68, 4)])?;
            let goal = place(goal, None);
            gate.attributes.insert(at(1, CLOSURE, 4), goal.clone());
            let moves = Value::from(1_u8);
            gate.attributes.insert(at(1, CLOSURE, 1), moves);
            let (house, _gate) = House::with(gate).await?;
            assert_eq!(house.state(ID).as_deref(), Some(state), "{goal:?}");
        }
    }
    Ok(())
}
