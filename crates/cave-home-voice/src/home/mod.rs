// SPDX-License-Identifier: Apache-2.0
//! What a family wants of its own home, in its own words.
//!
//! [`House::of`] looks at the home: what is in it, how that is called, in which
//! room it is and what it can do. [`House::hear`] says what a sentence means in
//! there, and does nothing. [`carry_out`] has the home do it.
//!
//! ```no_run
//! use cave_home_voice::Lang;
//! use cave_home_voice::home::{Heard, House, carry_out};
//!
//! # async fn run(home: &cave_home_hub::Home) -> Result<(), Box<dyn std::error::Error>> {
//! match House::of(home).hear("turn off all lamps in the kitchen", Lang::En) {
//!     Heard::Do(plan) => carry_out(home, &plan).await?,
//!     // Somebody would come in: only after a question.
//!     Heard::AskFirst(plan) => println!("Really? {:?}", plan.things),
//!     heard => println!("{heard:?}"),
//! }
//! # Ok(())
//! # }
//! ```
//!
//! What is not understood does nothing, and what could be two things is asked
//! back. Nothing here writes down what somebody has said: not in the log, and
//! not in an event.

mod can;
mod entrance;
mod hear;
mod kinds;
mod sentences;
mod tokens;

pub use hear::{Heard, Plan, Told};

use cave_home_automation::HassError;
use cave_home_hub::{Attributes, Home};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The home as somebody speaks of it, at one moment.
#[derive(Debug, Clone, Default)]
pub struct House {
    pub rooms: Vec<Room>,
    pub things: Vec<Thing>,
}

/// A room, and what the family calls it.
#[derive(Debug, Clone, Default)]
pub struct Room {
    pub id: String,
    /// The name that is shown, and the other ones.
    pub names: Vec<String>,
}

/// Something in the home that people use.
#[derive(Debug, Clone, Default)]
pub struct Thing {
    pub entity_id: String,
    pub domain: String,
    pub name: String,
    /// The device it belongs to. A lock with a battery in it is called by the
    /// name of the device.
    pub device: Option<Device>,
    /// The id of its room.
    pub room: Option<String>,
    pub state: String,
    pub attributes: Attributes,
    /// Its name, that of its device or that of its room says that people come in
    /// there: it may be the drive of a garage that is set up as a switch.
    pub may_open_entrance: bool,
}

/// A device with a name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// A service, and what it is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub domain: String,
    pub service: String,
    /// The ids of the entities.
    pub entities: Vec<String>,
    /// Everything else.
    pub data: Map<String, Value>,
}

impl Thing {
    /// The attribute `name`, if it is a text.
    fn text(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).and_then(Value::as_str)
    }

    /// The attribute `name`, if it is a number.
    fn number(&self, name: &str) -> Option<f64> {
        self.attributes.get(name).and_then(Value::as_f64)
    }

    fn is_there(&self) -> bool {
        self.state != "unavailable"
    }
}

impl House {
    /// The `home` as it is now: without its settings, and without what somebody
    /// has hidden.
    #[must_use]
    pub fn of(home: &Home) -> Self {
        let rooms = home.areas().list().into_iter().map(|area| Room {
            id: area.id,
            names: std::iter::once(area.name).chain(area.aliases).collect(),
        });
        let rooms: Vec<Room> = rooms.collect();
        let devices: BTreeMap<String, Device> = home
            .devices()
            .list()
            .into_iter()
            .filter_map(|device| {
                let name = device.display_name()?.to_owned();
                let id = device.id;
                Some((id.clone(), Device { id, name }))
            })
            .collect();
        let used = home.entities().list().into_iter().filter(|entity| {
            entity.entity_category.is_none() && !entity.hidden() && !entity.disabled()
        });
        let things = used.filter_map(|entity| {
            let state = home.states().get(&entity.entity_id)?;
            let room = home.entities().area_of(&entity.entity_id);
            let device = entity.device_id.and_then(|id| devices.get(&id).cloned());
            let name = state.name();
            let of_room = room.as_ref().and_then(|room| {
                let mut rooms = rooms.iter();
                rooms.find(|other| other.id == room.id)
            });
            let may_open_entrance = std::iter::once(&name)
                .chain(device.as_ref().map(|device| &device.name))
                .chain(of_room.into_iter().flat_map(|room| &room.names))
                .any(|name| entrance::is_named_so(name));
            Some(Thing {
                may_open_entrance,
                name,
                room: room.map(|room| room.id),
                device,
                entity_id: state.entity_id,
                domain: state.domain,
                state: state.state,
                attributes: state.attributes,
            })
        });
        let things = things.collect();
        Self { rooms, things }
    }
}

/// Have `home` do what is in `plan`, all of it, whatever one of the devices
/// says.
///
/// It asks nobody. A plan from [`Heard::AskFirst`] is for after the answer.
///
/// # Errors
/// The first one that a service or a device has given.
pub async fn carry_out(home: &Home, plan: &Plan) -> Result<(), HassError> {
    let mut done = Ok(());
    for call in &plan.calls {
        let mut data = call.data.clone();
        data.insert("entity_id".to_owned(), call.entities.clone().into());
        let data = Some(Value::Object(data));
        let services = home.services();
        let called = services.call(&call.domain, &call.service, data, None, false);
        done = done.and(called.await.map(|_| ()));
    }
    done
}
