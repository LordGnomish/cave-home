// SPDX-License-Identifier: Apache-2.0
//! The map of a robot as Valetudo gives it (`backend/lib/entities/map`), as
//! far as the home needs it: the rooms, the way, the robot and its dock.
//!
//! A map can be a megabyte of text, and comes every two seconds while the robot
//! drives. So it is read into what is needed of it and into nothing else, and
//! has limits: a map beyond them is no map.

use super::facts::{MOST, Room};
use serde::Deserialize;
use std::collections::BTreeMap;

/// The longest text that is read as a map.
pub const LONGEST_MAP: usize = 8 * 1024 * 1024;

/// How wide and how high a map can be, in pixels. Robots that build them have
/// a little over 5000 centimetres with 5 in a pixel.
const WIDEST: u32 = 8192;

/// How many rows are read. A house of 500 m² with walls everywhere has fewer.
const MOST_ROWS: usize = 400_000;

/// How many points of the way are read. A robot that cleans for hours leaves
/// some ten thousand.
const MOST_POINTS: usize = 200_000;

/// How many layers, and how many pieces of the way, are read. A flat has some
/// dozen rooms, and each of these needs room of its own.
const MOST_PIECES: usize = 1000;

/// A row of pixels: where it begins, and how many there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub x: u32,
    pub y: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Floor that belongs to no room.
    Floor,
    Wall,
    /// A room, by its place in [`Map::rooms`].
    Room(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub kind: Kind,
    pub rows: Vec<Row>,
}

/// A place, in centimetres from the top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Map {
    /// How many centimetres a pixel is wide and high.
    pub pixel: u32,
    pub rooms: Vec<Room>,
    pub layers: Vec<Layer>,
    /// Where the robot has been, one piece after the other.
    pub ways: Vec<Vec<Point>>,
    pub robot: Option<Point>,
    pub dock: Option<Point>,
}

/// The map as it comes. Everything else in it is skipped while it is read.
#[derive(Deserialize)]
struct Wire {
    #[serde(rename = "pixelSize")]
    pixel_size: u32,
    #[serde(default)]
    layers: Vec<WireLayer>,
    #[serde(default)]
    entities: Vec<WireEntity>,
}

#[derive(Deserialize)]
struct WireLayer {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "compressedPixels", default)]
    rows: Vec<u32>,
    #[serde(rename = "metaData", default)]
    about: AboutLayer,
}

#[derive(Deserialize, Default)]
struct AboutLayer {
    #[serde(rename = "segmentId", default)]
    id: Option<Id>,
    #[serde(default)]
    name: Option<String>,
}

/// The id of a room: a text, or a number in the maps of some robots.
#[derive(Deserialize)]
#[serde(untagged)]
enum Id {
    Text(String),
    Number(u64),
}

#[derive(Deserialize)]
struct WireEntity {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    points: Vec<i32>,
}

/// The list of numbers as groups of `N`. What is left over is left out.
fn groups<const N: usize, T: Copy + Default>(numbers: &[T]) -> impl Iterator<Item = [T; N]> + '_ {
    numbers.chunks_exact(N).map(|chunk| {
        let mut group = [T::default(); N];
        group.copy_from_slice(chunk);
        group
    })
}

impl Map {
    /// Read a map. The error is for the log.
    pub fn read(text: &[u8]) -> Result<Self, String> {
        if text.len() > LONGEST_MAP {
            return Err("the map is too large".to_owned());
        }
        let wire: Wire = serde_json::from_slice(text).map_err(|error| error.to_string())?;
        if !(1..=1000).contains(&wire.pixel_size) {
            return Err("the map has no scale".to_owned());
        }
        let rows = wire.layers.iter().map(|layer| layer.rows.len() / 3);
        if rows.sum::<usize>() > MOST_ROWS || wire.layers.len() > MOST_PIECES {
            return Err("the map is too large".to_owned());
        }
        let mut map = Self {
            pixel: wire.pixel_size,
            ..Self::default()
        };
        let mut known = BTreeMap::new();
        for layer in wire.layers {
            let kind = match layer.kind.as_str() {
                "floor" => Kind::Floor,
                "wall" => Kind::Wall,
                "segment" => {
                    let id = match layer.about.id {
                        Some(Id::Text(id)) => id,
                        Some(Id::Number(id)) => id.to_string(),
                        None => continue,
                    };
                    let room = Room::new(&id, layer.about.name.as_deref());
                    let Some(room) = room.filter(|_| map.rooms.len() < MOST) else {
                        continue;
                    };
                    let next = map.rooms.len();
                    let place = *known.entry(id).or_insert(next);
                    if place == next {
                        map.rooms.push(room);
                    }
                    Kind::Room(place)
                }
                _ => continue,
            };
            let rows = groups(&layer.rows)
                .map(|[x, y, count]| Row { x, y, count })
                .filter(|row| {
                    let is_within = |start: u32, count: u32| {
                        start.checked_add(count).is_some_and(|end| end <= WIDEST)
                    };
                    row.count > 0 && is_within(row.x, row.count) && is_within(row.y, 1)
                });
            let rows: Vec<Row> = rows.collect();
            if !rows.is_empty() {
                map.layers.push(Layer { kind, rows });
            }
        }
        let ways = wire.entities.iter().filter(|entity| entity.kind == "path");
        let points = ways.clone().map(|way| way.points.len() / 2);
        if points.sum::<usize>() > MOST_POINTS || ways.count() > MOST_PIECES {
            return Err("the map is too large".to_owned());
        }
        for entity in wire.entities {
            let mut points = groups(&entity.points).map(|[x, y]| Point { x, y });
            match entity.kind.as_str() {
                "path" if entity.points.len() > 1 => map.ways.push(points.collect()),
                "robot_position" => map.robot = points.next(),
                "charger_location" => map.dock = points.next(),
                _ => {}
            }
        }
        Ok(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(map: &serde_json::Value) -> Result<Map, String> {
        Map::read(map.to_string().as_bytes())
    }

    #[test]
    fn a_map_is_read() {
        let map = read(&json!({
            "__class": "ValetudoMap", "metaData": {"version": 2, "nonce": "x"},
            "size": {"x": 5120, "y": 5120}, "pixelSize": 5,
            "layers": [
                {"__class": "MapLayer", "type": "floor", "pixels": [], "metaData": {"area": 25},
                 "dimensions": {"x": {"min": 1}}, "compressedPixels": [1, 2, 3, 9, 9, 0, 7]},
                {"type": "segment", "metaData": {"segmentId": "16", "name": "Kitchen", "active": true},
                 "compressedPixels": [10, 2, 3, 10, 3, 3]},
                {"type": "segment", "metaData": {"segmentId": 17, "name": "17"},
                 "compressedPixels": [20, 2, 1]},
                {"type": "segment", "metaData": {"segmentId": "16"}, "compressedPixels": [40, 2, 1]},
                {"type": "segment", "metaData": {}, "compressedPixels": [30, 2, 1]},
                {"type": "wall", "compressedPixels": [8190, 1, 2, 8190, 1, 3, 1, 8192, 1, 4_294_967_295_u32, 1, 9]},
                {"type": "lawn"},
            ],
            "entities": [
                {"type": "path", "points": [0, 1, 2, 3, 4]},
                {"type": "path", "points": [-5, 6]},
                {"type": "robot_position", "points": [100, 200], "metaData": {"angle": 90}},
                {"type": "charger_location", "points": [50, 60]},
                {"type": "no_go_area", "points": [0, 0, 1, 1]},
            ],
        }));
        let row = |x, y, count| Row { x, y, count };
        let layer = |kind, rows: &[Row]| Layer {
            kind,
            rows: rows.to_vec(),
        };
        let expected = Map {
            pixel: 5,
            rooms: vec![
                Room {
                    id: "16".to_owned(),
                    name: Some("Kitchen".to_owned()),
                },
                Room {
                    id: "17".to_owned(),
                    name: None,
                },
            ],
            layers: vec![
                layer(Kind::Floor, &[row(1, 2, 3)]),
                layer(Kind::Room(0), &[row(10, 2, 3), row(10, 3, 3)]),
                layer(Kind::Room(1), &[row(20, 2, 1)]),
                // The rest of the kitchen, behind a wall.
                layer(Kind::Room(0), &[row(40, 2, 1)]),
                layer(Kind::Wall, &[row(8190, 1, 2)]),
            ],
            ways: vec![
                vec![Point { x: 0, y: 1 }, Point { x: 2, y: 3 }],
                vec![Point { x: -5, y: 6 }],
            ],
            robot: Some(Point { x: 100, y: 200 }),
            dock: Some(Point { x: 50, y: 60 }),
        };
        assert_eq!(map, Ok(expected));
    }

    #[test]
    fn what_is_no_map_is_an_error() {
        for map in [
            json!({}),
            json!([]),
            json!({"pixelSize": 0}),
            json!({"pixelSize": 100_000}),
            json!({"pixelSize": 5, "layers": [{"type": "wall", "compressedPixels": [-1, 0, 1]}]}),
        ] {
            assert!(read(&map).is_err(), "{map}");
        }
        let long = format!("{{\"pixelSize\": 5}}{}", " ".repeat(LONGEST_MAP));
        assert_eq!(
            Map::read(long.as_bytes()),
            Err("the map is too large".to_owned())
        );
        let rows = [1, 1, 1].repeat(MOST_ROWS / 2 + 1);
        let layer = json!({"type": "wall", "compressedPixels": rows});
        let many = json!({"pixelSize": 5, "layers": [layer, layer]});
        assert_eq!(read(&many), Err("the map is too large".to_owned()));
    }

    #[test]
    fn a_way_has_an_end_and_what_is_empty_is_not_there() {
        let half: Vec<u8> = vec![7; MOST_POINTS];
        let way = json!({"type": "path", "points": half});
        let nothing = json!({"type": "path", "points": [1]});
        let empty = json!({"type": "wall", "compressedPixels": []});
        let map = |entities: serde_json::Value| json!({"pixelSize": 5, "layers": [empty, empty], "entities": entities});
        let good = read(&map(json!([way, nothing, way, nothing])));
        let good = good.map(|map| (map.ways.len(), map.layers.len()));
        assert_eq!(good, Ok((2, 0)));
        let one_more = json!({"type": "path", "points": [1, 2]});
        let long = read(&map(json!([way, one_more, way])));
        assert_eq!(long, Err("the map is too large".to_owned()));
    }

    /// A flat has some dozen of them.
    #[test]
    fn a_map_has_so_many_pieces() {
        let layer = json!({"type": "wall", "compressedPixels": [1, 1, 1]});
        let way = json!({"type": "path", "points": [1, 1]});
        for (count, is_a_map) in [(1000, true), (1001, false)] {
            let layers = json!({"pixelSize": 5, "layers": vec![&layer; count]});
            let ways = json!({"pixelSize": 5, "entities": vec![&way; count]});
            for map in [layers, ways] {
                assert_eq!(read(&map).is_ok(), is_a_map, "{count}");
            }
        }
    }
}
