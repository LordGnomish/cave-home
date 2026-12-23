// SPDX-License-Identifier: Apache-2.0
//! What a robot can be asked for besides what the home knows of every robot
//! vacuum.
//!
//! `vacuum.clean_area` is that of Home Assistant, release 2026.5.2
//! (`components/vacuum/__init__.py`): the rooms of the home are named, and
//! somebody has to know which rooms of the robot they are. There a person says
//! so in a dialogue; here they are those with the same name, or those in the
//! settings.

use super::control::Reached;
use super::facts::{Ability, Room};
use super::order::Order;
use super::robots::PLATFORM;
use super::view::CLEAN_AREA;
use crate::map::Zone;
use cave_home_core::util::slugify;
use cave_home_hub::service::{Asked, EntityService, Field, Fields, ServiceHandle, Whom};
use cave_home_hub::{ControlError, Home, Refused};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

const ROBOTS: Whom = Whom::Platform {
    platform: PLATFORM,
    domain: "vacuum",
};

/// How often somebody can have it go over the same floor, if it has not said.
const MOST_ROUNDS: u32 = 10;

/// How far a place on a map can be from its corner, in centimetres.
const FARTHEST: i64 = 100_000;

/// Which rooms of the robots belong to a room of the home, by its id, where the
/// names do not say it.
pub type RoomNames = BTreeMap<String, Vec<String>>;

/// The words in `field`: one, or a list of them, and at least one.
fn some_words(field: Field<'_>) -> Result<Vec<String>, String> {
    let word = |value: &Value| match value {
        Value::String(word) => Some(word.trim().to_owned()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    let words = match field.value() {
        Value::Array(list) => list.iter().map(word).collect(),
        value => word(value).map(|word| vec![word]),
    };
    let words = words.filter(|words: &Vec<String>| {
        !words.is_empty() && words.iter().all(|word| !word.is_empty())
    });
    words.ok_or_else(|| field.takes("the names of one or more rooms"))
}

/// How often it is to go over the floor.
fn rounds(fields: Fields<'_>) -> Result<u32, String> {
    let Some(field) = fields.get("repeats") else {
        return Ok(1);
    };
    let rounds = field.whole_in(1..=i64::from(MOST_ROUNDS))?;
    u32::try_from(rounds).map_err(|_| field.takes("a number"))
}

fn place(value: &Value) -> Option<i32> {
    let place = value.as_i64()?;
    let is_near = (-FARTHEST..=FARTHEST).contains(&place);
    i32::try_from(place).ok().filter(|_| is_near)
}

/// One zone or a list of them, each with four numbers.
fn zones(field: Field<'_>) -> Result<Vec<Zone>, String> {
    let zone = |value: &Value| {
        let corners: Option<Vec<i32>> = value.as_array()?.iter().map(place).collect();
        let &[left, top, right, bottom] = corners?.as_slice() else {
            return None;
        };
        Zone::new(left, top, right, bottom).ok()
    };
    let zones = zone(field.value()).map(|zone| vec![zone]).or_else(|| {
        let list = field.value().as_array()?;
        list.iter().map(zone).collect()
    });
    let zones = zones.filter(|zones| (1..=10).contains(&zones.len()));
    zones.ok_or_else(|| {
        field.takes("up to ten areas, each as `[left, top, right, bottom]` in centimetres,")
    })
}

/// The room that somebody means with `word`: its name, or its number.
fn room<'r>(rooms: &'r [Room], word: &str) -> Option<&'r Room> {
    let name = slugify(word);
    let by_name = |room: &&Room| {
        let own = room.name.as_deref().map(slugify);
        !name.is_empty() && own.as_deref() == Some(&*name)
    };
    let by_id = |room: &&Room| room.id == word;
    rooms
        .iter()
        .find(by_name)
        .or_else(|| rooms.iter().find(by_id))
}

const fn unsuitable(why: String) -> ControlError {
    ControlError::Unsuitable(why)
}

/// What `rooms` are called, for whoever has named another one.
fn names(rooms: &[Room]) -> String {
    let names: Vec<&str> = rooms.iter().map(Room::shown).collect();
    names.join("`, `")
}

/// What `words` mean, each room once and in their order.
fn chosen(rooms: &[Room], words: &[String]) -> Result<Vec<String>, ControlError> {
    let mut ids = Vec::new();
    for word in words {
        let Some(room) = room(rooms, word) else {
            let known = names(rooms);
            return Err(unsuitable(if known.is_empty() {
                "the robot vacuum does not know any room yet".to_owned()
            } else {
                format!("the robot vacuum knows no room `{word}`, but `{known}`")
            }));
        };
        if !ids.contains(&room.id) {
            ids.push(room.id.clone());
        }
    }
    Ok(ids)
}

/// Offer the services, for as long as the handles live.
pub fn offer(
    home: &Home,
    reached: &Arc<Reached>,
    names: RoomNames,
) -> Result<Vec<ServiceHandle>, Refused> {
    let names = Arc::new(names);
    let area = EntityService::new("vacuum", "clean_area", ROBOTS, |fields| {
        some_words(fields.need("cleaning_area_id")?)
    });
    let area = area.takes(&["cleaning_area_id"]).needs(&[CLEAN_AREA]);
    let areas = {
        let (reached, home) = (reached.clone(), home.clone());
        home.clone().add_service(area, move |asked, areas| {
            clean_areas(home.clone(), reached.clone(), names.clone(), asked, areas)
        })?
    };

    let rooms = EntityService::new(PLATFORM, "clean_rooms", ROBOTS, |fields| {
        let in_order = fields.get("in_order").map(Field::yes_or_no).transpose()?;
        let rooms = some_words(fields.need("rooms")?)?;
        Ok((rooms, rounds(fields)?, in_order.unwrap_or(false)))
    });
    let rooms = rooms
        .takes(&["rooms", "repeats", "in_order"])
        .needs(&[CLEAN_AREA]);
    let rooms = {
        let reached = reached.clone();
        home.add_service(rooms, move |asked, (rooms, rounds, in_order)| {
            clean_rooms(reached.clone(), asked, rooms, rounds, in_order)
        })?
    };

    let zone = EntityService::new(PLATFORM, "clean_zone", ROBOTS, |fields| {
        Ok((zones(fields.need("zone")?)?, rounds(fields)?))
    });
    let zone = {
        let reached = reached.clone();
        home.add_service(
            zone.takes(&["zone", "repeats"]),
            move |asked, (zones, rounds)| {
                let order = Order::Zones { zones, rounds };
                send(reached.clone(), asked, Ability::Zones, order)
            },
        )?
    };

    let go = EntityService::new(PLATFORM, "go_to", ROBOTS, |fields| {
        let place = |name| {
            let place = fields.need(name)?.whole_in(-FARTHEST..=FARTHEST)?;
            i32::try_from(place).map_err(|error| error.to_string())
        };
        Ok((place("x")?, place("y")?))
    });
    let go = {
        let reached = reached.clone();
        home.add_service(go.takes(&["x", "y"]), move |asked, (x, y)| {
            let order = Order::GoTo { x, y };
            send(reached.clone(), asked, Ability::GoTo, order)
        })?
    };
    Ok(vec![areas, rooms, zone, go])
}

type Answer = Result<Option<Value>, ControlError>;

/// Which robot an entity is. It is the robot itself, not one of its parts.
async fn send(reached: Arc<Reached>, asked: Asked, ability: Ability, order: Order) -> Answer {
    let reach = reached.get(&asked.entity.unique_id)?;
    if !reach.can.has(ability) {
        return Err(ControlError::NotSupported);
    }
    reach.way.send(&order).await?;
    Ok(None)
}

async fn clean_rooms(
    reached: Arc<Reached>,
    asked: Asked,
    rooms: Vec<String>,
    rounds: u32,
    in_order: bool,
) -> Answer {
    let reach = reached.get(&asked.entity.unique_id)?;
    let ids = chosen(&reach.rooms, &rooms)?;
    if let Some(most) = reach.can.rounds.filter(|most| rounds > *most) {
        let why = format!("the robot vacuum goes over a room at most {most} times in one go");
        return Err(unsuitable(why));
    }
    if in_order && !reach.can.has(Ability::InOrder) {
        let why = "the robot vacuum chooses the order of the rooms by itself";
        return Err(unsuitable(why.to_owned()));
    }
    let order = Order::Rooms {
        ids,
        rounds,
        in_order,
    };
    send(reached, asked, Ability::Rooms, order).await
}

/// Clean the rooms of the home `areas`, as far as this robot has them. As in
/// Home Assistant it is an error if none of the robots has one of them, and
/// what there is of the others is cleaned all the same.
async fn clean_areas(
    home: Home,
    reached: Arc<Reached>,
    names: Arc<RoomNames>,
    asked: Asked,
    areas: Vec<String>,
) -> Answer {
    let own = reached.get(&asked.entity.unique_id)?.rooms;
    let all = reached.rooms();
    let (mut ids, mut missing) = (Vec::new(), Vec::new());
    for area in areas {
        // The rooms of a robot that are this room of the home.
        let words = names.get(&area).cloned().or_else(|| {
            let known = home.areas().get(&area)?;
            Some(vec![known.name])
        });
        let words = words.unwrap_or_default();
        if !words.iter().any(|word| room(&all, word).is_some()) {
            missing.push(area);
        }
        for room in words.iter().filter_map(|word| room(&own, word)) {
            if !ids.contains(&room.id) {
                ids.push(room.id.clone());
            }
        }
    }
    if !ids.is_empty() {
        let order = Order::Rooms {
            ids,
            rounds: 1,
            in_order: false,
        };
        send(reached, asked, Ability::Rooms, order).await?;
    }
    if missing.is_empty() {
        return Ok(None);
    }
    let (missing, known) = (missing.join("`, `"), self::names(&own));
    Err(unsuitable(format!(
        "no robot vacuum knows the room `{missing}`; this one knows `{known}` — call the rooms \
         the same in your home and on the map of the robot vacuum"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rooms() -> Vec<Room> {
        let rooms = [("1", Some("2")), ("2", Some("Çocuk odası")), ("3", None)];
        rooms
            .into_iter()
            .filter_map(|(id, name)| Room::new(id, name))
            .collect()
    }

    #[test]
    fn a_room_is_named_by_its_name_or_its_number() {
        let rooms = rooms();
        let id = |word| room(&rooms, word).map(|room| room.id.as_str());
        assert_eq!(id("çocuk  Odası"), Some("2"));
        assert_eq!(id("3"), Some("3"));
        // Somebody has called a room by the number of another one.
        assert_eq!(id("2"), Some("1"));
        assert_eq!(id("Kitchen"), None);
        assert_eq!(id(""), None);
        assert_eq!(id("!"), None);
    }

    #[test]
    fn rooms_are_cleaned_once_and_in_the_order_of_the_call() {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        let ids: Vec<String> = words(&["3", "Çocuk odası", "3"]);
        assert_eq!(chosen(&rooms(), &ids), Ok(words(&["3", "2"])));
        let why = "the robot vacuum knows no room `Bath`, but `2`, `Çocuk odası`, `3`";
        let bath: Vec<String> = words(&["3", "Bath"]);
        assert_eq!(chosen(&rooms(), &bath), Err(unsuitable(why.to_owned())));
        let why = "the robot vacuum does not know any room yet";
        assert_eq!(chosen(&[], &bath), Err(unsuitable(why.to_owned())));
    }
}
