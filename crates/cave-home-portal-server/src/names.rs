// SPDX-License-Identifier: Apache-2.0
//! What happens when somebody gives a device or a room another name, or a
//! device another room, or removes a room that nobody needs any more.
//!
//! The ids stay, and so do the rules and scenes that go by them. A room is
//! made before anything else is done: it is the one thing that can be refused,
//! and then nothing has changed.

use crate::form::Form;
use crate::view;
use cave_home_hub::{Home, Refused};
use cave_home_portal::page::Problem;
use cave_home_portal::serving::{LONGEST_NAME, field};

/// Give the device `id` the name and the room that `form` says.
///
/// # Errors
/// [`Problem::NoDevice`], [`Problem::NoRoom`], [`Problem::RoomWithoutName`],
/// and [`Problem::OldPage`] for a form that the page does not have.
pub fn of_a_device(home: &Home, id: &str, form: &Form) -> Result<(), Problem> {
    let state = home.states().get(id).ok_or(Problem::NoDevice)?;
    let now = view::kind(id).map(|_| state.name());
    let now = now.ok_or(Problem::NoDevice)?;
    let given = form.field(field::NAME).ok_or(Problem::OldPage)?;
    let chosen = form.field(field::ROOM).ok_or(Problem::OldPage)?;
    let new_room = name(form, field::NEW_ROOM)?;
    // One that the device has given itself may be longer than a field takes.
    let new_name = if view::own(home, id).is_some_and(|(own, _)| own.is_called(given.trim())) {
        // The page has shown it in the language of its reader. It is no name that
        // somebody gives.
        Some(String::new())
    } else if given.trim() == now.trim() {
        None
    } else {
        Some(name(form, field::NAME)?)
    };

    let room = if !new_room.is_empty() {
        Some(room_called(home, &new_room)?)
    } else if chosen.is_empty() {
        None
    } else {
        let room = home.areas().get(chosen).ok_or(Problem::NoRoom)?;
        Some(room.id)
    };
    let is_in = home.entities().area_of(id).map(|room| room.id);
    if room != is_in {
        let with_others = form.field(field::OTHERS).is_some();
        place(home, id, room.as_deref(), with_others).map_err(|why| problem(&why))?;
    }
    if let Some(name) = new_name {
        let name = (!name.is_empty()).then_some(&*name);
        let renamed = home.entities().rename(id, name);
        renamed.map_err(|why| problem(&why))?;
    }
    Ok(())
}

/// Give the room `id` the name that `form` says.
///
/// # Errors
/// [`Problem::NoRoom`], [`Problem::RoomExists`], [`Problem::RoomWithoutName`],
/// and [`Problem::OldPage`] for a form that the page does not have.
pub fn of_a_room(home: &Home, id: &str, form: &Form) -> Result<(), Problem> {
    let name = name(form, field::NAME)?;
    let renamed = home.areas().rename(id, &name);
    renamed.map(drop).map_err(|why| problem(&why))
}

/// Whether nothing at all is in the room `id`, also nothing that no page has a
/// tile for.
pub fn is_empty(home: &Home, id: &str) -> bool {
    let entities = home.entities().list();
    let is_here = |entity_id: &str| {
        let room = home.entities().area_of(entity_id);
        room.is_some_and(|room| room.id == id)
    };
    let mut devices = home.devices().list().into_iter();
    !entities.iter().any(|entity| is_here(&entity.entity_id))
        && !devices.any(|device| device.area_id.as_deref() == Some(id))
}

/// Remove the room `id`. One that has something in it has no button for that.
///
/// # Errors
/// [`Problem::NoRoom`] and [`Problem::OldPage`].
pub fn remove_room(home: &Home, id: &str) -> Result<(), Problem> {
    home.areas().get(id).ok_or(Problem::NoRoom)?;
    if !is_empty(home, id) {
        return Err(Problem::OldPage);
    }
    home.areas().remove(id).map_err(|why| problem(&why))
}

/// What somebody has written into the field `field`, without what nobody sees.
fn name(form: &Form, field: &str) -> Result<String, Problem> {
    let written = form.field(field).ok_or(Problem::OldPage)?;
    let name: String = written.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim();
    if name.chars().count() > LONGEST_NAME {
        return Err(Problem::OldPage);
    }
    Ok(name.to_owned())
}

/// The id of the room called `name`, which is made if there is none. The home
/// takes two names for one if they differ in capital letters and blanks alone.
fn room_called(home: &Home, name: &str) -> Result<String, Problem> {
    let same = |name: &str| name.to_lowercase().replace(' ', "");
    match home.areas().create(name) {
        Ok(room) => Ok(room.id),
        Err(why @ Refused::RoomExists(_)) => {
            let mut rooms = home.areas().list().into_iter();
            let there = rooms.find(|room| same(&room.name) == same(name));
            there.map(|room| room.id).ok_or_else(|| problem(&why))
        }
        Err(why) => Err(problem(&why)),
    }
}

/// Bring the device `id` to `room`, or to none: all that belongs to it, or this
/// part alone. The page does not ask about a part that it has no tile for, so
/// one like that comes along.
fn place(home: &Home, id: &str, room: Option<&str>, with_others: bool) -> Result<(), Refused> {
    let entities = home.entities();
    let device = entities.get(id).and_then(|entity| entity.device_id);
    let parts: Vec<_> = entities
        .list()
        .into_iter()
        .filter(|one| device.is_some() && one.device_id == device)
        .collect();
    let shown = parts
        .iter()
        .filter(|part| view::kind(&part.entity_id).is_some());
    let is_alone = shown.count() == 1;
    match device {
        Some(device) if with_others || is_alone => {
            home.devices().set_area(&device, room)?;
            // One that has a room of its own would stay there.
            for part in parts.iter().filter(|part| part.area_id.is_some()) {
                entities.set_area(&part.entity_id, None)?;
            }
        }
        _ => {
            entities.set_area(id, room)?;
        }
    }
    Ok(())
}

/// What a person reads about it.
const fn problem(why: &Refused) -> Problem {
    match why {
        Refused::NoEntity(_) | Refused::NoDevice(_) => Problem::NoDevice,
        Refused::NoRoom(_) => Problem::NoRoom,
        Refused::RoomExists(_) => Problem::RoomExists,
        Refused::RoomWithoutName => Problem::RoomWithoutName,
        _ => Problem::Hub,
    }
}
