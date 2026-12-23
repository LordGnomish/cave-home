// SPDX-License-Identifier: Apache-2.0
//! The map, its rooms and its picture.

use super::super::map::Map;
use super::super::picture::draw;
use super::flat::{attributes, large_map, layer, map, map_of, robbie, rooms_of, status, with};
use super::robot::{TestRobot, Wrong};
use super::support::{House, TestError, TestResult, with_robot};
use crate::valetudo::LARGEST_PICTURE;
use crate::valetudo::map::LONGEST_MAP;
use serde_json::{Value, json};

fn picture_of(map: &Value) -> Result<String, TestError> {
    let map = Map::read(map.to_string().as_bytes())?;
    Ok(draw(&map).ok_or("no picture")?)
}

/// The texts of a picture.
fn names(picture: &str) -> Vec<&str> {
    let texts = picture.split("<text ").skip(1);
    let texts = texts.filter_map(|text| text.split_once('>')?.1.split_once("</text>"));
    texts.map(|(name, _)| name).collect()
}

/// The numbers of an attribute, one for each time it is there.
fn numbers(picture: &str, name: &str) -> Vec<f64> {
    let begin = format!(" {name}=\"");
    let values = picture.split(begin.as_str()).skip(1);
    values
        .filter_map(|value| value.split_once('"')?.0.parse().ok())
        .collect()
}

#[test]
fn the_picture_of_the_flat() -> TestResult {
    let picture = picture_of(&map())?;
    // 138 pixels wide and 92 high, ten units each.
    let begin = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1380 920\">";
    assert!(picture.starts_with(begin), "{picture}");
    assert!(picture.ends_with("</svg>"));
    assert_eq!(names(&picture), ["Kitchen", "Çocuk odası", "Bath", "Hall"]);
    // The kitchen is one rectangle, the wall another one.
    assert!(picture.contains("d=\"M00 00h600v500h-600z\""), "{picture}");
    assert!(picture.contains("fill=\"#555555\" d=\"M00 500h1320v20h-1320z\""));
    // The dock at 8 m and 8.5 m, and the robot at 6 m and 6 m of the map.
    assert_eq!(numbers(&picture, "cx"), [600.0, 200.0]);
    assert_eq!(numbers(&picture, "cy"), [700.0, 200.0]);
    assert!(picture.contains("d=\"M600 700L200 700L200 200\""));
    // The name of the kitchen is in the kitchen.
    let (x, y) = (numbers(&picture, "x")[0], numbers(&picture, "y")[0]);
    assert!(
        (0.0..600.0).contains(&x) && (0.0..500.0).contains(&y),
        "{x} {y}"
    );
    // Two rooms next to each other have different colours. The bath and the
    // room of the children do not touch.
    let fills = picture.split("<path fill=\"").skip(1);
    let fills: Vec<&str> = fills
        .filter_map(|fill| Some(fill.split_once('"')?.0))
        .collect();
    let [floor, kitchen, children, bath, hall, wall, _way] = fills.as_slice() else {
        return Err(format!("{fills:?}").into());
    };
    assert_eq!((*floor, *wall), ("#dddddd", "#555555"));
    for (one, other) in [
        (kitchen, children),
        (kitchen, bath),
        (kitchen, hall),
        (children, hall),
        (bath, hall),
    ] {
        assert_ne!(one, other, "{fills:?}");
    }
    Ok(())
}

#[test]
fn thirty_rooms_are_small_enough_for_an_old_tablet() -> TestResult {
    let picture = picture_of(&large_map())?;
    assert_eq!(names(&picture).len(), 30);
    assert_eq!(names(&picture)[29], "Room 30");
    assert!(picture.len() < 8 * 1024, "{}", picture.len());
    Ok(())
}

/// A name is what a person has typed on some page.
#[test]
fn a_name_stays_a_name() -> TestResult {
    let about = json!({"segmentId": "1", "name": "<b onload='x'>&\""});
    let map = map_of(&[layer("segment", &about, [0, 0, 10, 10])]);
    let picture = picture_of(&map)?;
    assert_eq!(names(&picture), ["&lt;b onload=&#39;x&#39;&gt;&amp;&quot;"]);
    Ok(())
}

/// Walls everywhere, in a pattern that has nothing to put together, and a way
/// through all of it.
#[test]
fn no_map_makes_a_large_picture() -> TestResult {
    let pixels = (0..160_u32).flat_map(|y| (0..80_u32).map(move |x| [x * 2 + y % 2, y, 1]));
    let pixels: Vec<u32> = pixels.flatten().collect();
    let noise = json!({"type": "wall", "compressedPixels": pixels});
    let way: Vec<i32> = (0..200_000).map(|step| (step * 7919) % 800).collect();
    let mut map = map_of(&[noise]);
    map["entities"] = json!([{"type": "path", "points": way}]);
    let picture = picture_of(&map)?;
    assert!(picture.len() <= LARGEST_PICTURE, "{}", picture.len());
    // Twice as large cells are enough.
    assert!(
        picture.contains("viewBox=\"0 0 800 800\""),
        "{}",
        &picture[..80]
    );
    assert!(picture.contains("stroke=\"#ffffff\""));
    Ok(())
}

#[test]
fn a_map_with_nothing_on_it_has_no_picture() -> TestResult {
    let map = Map::read(map_of(&[]).to_string().as_bytes())?;
    assert_eq!(draw(&map), None);
    // One pixel is enough, in the last corner there is.
    let map = map_of(&[layer("floor", &json!({}), [8191, 8191, 1, 1])]);
    assert!(picture_of(&map)?.contains("viewBox=\"0 0 10 10\""));
    Ok(())
}

/// What is far outside is not drawn, and changes nothing else.
#[test]
fn a_robot_that_is_lost_is_not_on_the_picture() -> TestResult {
    let mut map = map();
    map["entities"] = json!([
        {"type": "robot_position", "points": [-2_000_000_000, 2_000_000_000]},
        {"type": "path", "points": [600, 600, 900_000, 600, 650, 600, 700, 600]},
    ]);
    let picture = picture_of(&map)?;
    assert!(!picture.contains("<circle"));
    assert!(
        picture.contains("d=\"M200 200M300 200L400 200\""),
        "{picture}"
    );
    Ok(())
}

#[tokio::test]
async fn the_home_has_the_picture_and_not_the_state() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    let has_picture = |house: &House| {
        let vacuums = house.vacuums();
        vacuums.is_ok_and(|vacuums| vacuums.picture("vacuum.robbie").is_some())
    };
    house.until("there is a picture", has_picture).await?;
    let picture = house.vacuums()?.picture("vacuum.robbie");
    assert_eq!(picture, Some(picture_of(&map())?));
    for other in ["sensor.robbie_battery", "vacuum.nobody", "light.desk"] {
        assert_eq!(house.vacuums()?.picture(other), None);
    }
    let shown = house.attributes("vacuum.robbie").to_string();
    assert!(shown.len() < 1024, "{shown}");
    let address = robot.switch_off().await;
    house.until_it_is("vacuum.robbie", "unavailable").await?;
    assert!(!has_picture(&house));
    let _robot = TestRobot::start_at(address, robbie()).await?;
    house.until("the picture is back", has_picture).await?;
    house.stop().await
}

/// Somebody has divided the hall and given a room another name.
#[tokio::test]
async fn rooms_follow_the_map() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    robot.has_map(&large_map()).await?;
    house
        .until("there are thirty rooms", |house| {
            let rooms = &house.attributes("vacuum.robbie")["rooms"];
            rooms.as_object().map(serde_json::Map::len) == Some(30) && rooms["30"] == "Room 30"
        })
        .await?;
    // A robot that has forgotten its map cannot be sent to a room.
    robot.has_map(&map_of(&[])).await?;
    house
        .until("there is none", |house| {
            let attributes = house.attributes("vacuum.robbie");
            let features = attributes["supported_features"].as_u64();
            attributes["rooms"] == json!({}) && features.is_some_and(|can| can & 16384 == 0)
        })
        .await?;
    house.stop().await
}

/// The map is one thing, and the robot another.
#[tokio::test]
async fn a_map_that_is_too_large_or_broken_takes_nothing_else_with_it() -> TestResult {
    let robot = TestRobot::start(robbie()).await?;
    robot.goes_wrong("robot/state/map", Wrong::IsEndless);
    let house = House::start(with_robot(&robot)?)?;
    house.until_it_is("vacuum.robbie", "docked").await?;
    let stream = "robot/state/map/sse";
    robot
        .says(stream, b"data: {\"pixelSize\": 5, \"layers\": 7}\n\n")
        .await?;
    let filler = vec![b' '; 1024 * 1024];
    robot.says(stream, b"data: ").await?;
    for _ in 0..=LONGEST_MAP / filler.len() {
        robot.says(stream, &filler).await?;
    }
    robot.says(stream, b"\n\n").await?;
    robot
        .becomes(with(&attributes(), status("cleaning")))
        .await?;
    house.until_it_is("vacuum.robbie", "cleaning").await?;
    assert_eq!(house.vacuums()?.picture("vacuum.robbie"), None);
    // The next one is a good one, and comes on the same stream.
    let opened = robot.times(stream);
    robot.has_map(&map()).await?;
    house
        .until("there is a picture", |house| {
            let vacuums = house.vacuums();
            vacuums.is_ok_and(|vacuums| vacuums.picture("vacuum.robbie").is_some())
        })
        .await?;
    assert_eq!(robot.times(stream), opened);
    house.stop().await
}

/// The rooms in the flat are those that its robot names.
#[test]
fn the_flat_is_one_flat() {
    let rooms = rooms_of(&map());
    assert_eq!(rooms.as_array().map(Vec::len), Some(4));
    assert_eq!(rooms[1]["name"], "Çocuk odası");
}
