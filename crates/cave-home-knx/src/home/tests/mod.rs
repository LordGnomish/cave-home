// SPDX-License-Identifier: Apache-2.0
//! What goes by the clock, with a clock that the test turns.

mod asking;
mod climate;
mod courses;
mod cover;
mod house;
mod light;
mod travel;

use super::house::{Entity, House};
use super::{PLATFORM, Pace, thing};
use crate::installation;
use cave_home_hub::{Home, HomeConfig, NewEntity};
use std::path::PathBuf;
use std::time::Duration;

const fn ms(milliseconds: u64) -> Duration {
    Duration::from_millis(milliseconds)
}

const fn minutes(minutes: u64) -> Duration {
    Duration::from_secs(minutes * 60)
}

/// The folder of a home, removed when the test is over.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A home for the test `name`.
fn home(name: &str) -> Result<(Home, Folder), Box<dyn std::error::Error>> {
    let name = format!("cave-home-knx-{name}-{}", std::process::id());
    let folder = Folder(std::env::temp_dir().join(name));
    std::fs::create_dir_all(&folder.0)?;
    let data_dir = folder.0.clone();
    Ok((Home::start(HomeConfig { data_dir })?, folder))
}

/// The things in `text`, in this home.
fn house(home: &Home, text: &str) -> Result<House, Box<dyn std::error::Error>> {
    let installation = installation::from_text(text).map_err(|all| format!("{all:?}"))?;
    let mut entities = Vec::new();
    for described in installation.entities {
        let new = NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: described.kind.unique_id(),
            domain: described.kind.part().domain().to_owned(),
            name: described.name.clone(),
            device: None,
        };
        entities.push(Entity {
            own: home.add(new, None)?,
            name: described.name,
            place: described.place,
            sync: described.sync,
            thing: thing::thing(described.kind, home.clock()),
        });
    }
    let way = "the bus of the test".to_owned();
    Ok(House::new(way, entities, Pace::default()))
}
