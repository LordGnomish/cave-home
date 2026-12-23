// SPDX-License-Identifier: Apache-2.0
//! What happens when somebody presses the button for all lights or all blinds
//! of a room, or of the home.
//!
//! It is one call of a service of the home, for a room or for everything.
//! "All blinds" is a call for what has said that it is a blind, by the ids: a
//! door is in the same room, and must not move.

use crate::limits::TIME_FOR_A_DEVICE;
use crate::refusal::Refusal;
use crate::view::View;
use cave_home_hub::{HassError, Home};
use cave_home_portal::page::Problem;
use cave_home_portal::together::{Kinds, Together};
use serde_json::json;
use tokio::time::timeout;

/// Do `what` in the room `room`, or with `None` in all of the home.
///
/// # Errors
/// [`Problem::NoRoom`], and [`Problem::NotAll`] when some of the devices have
/// not done it. The others have.
pub async fn carry_out(home: &Home, room: Option<&str>, what: Together) -> Result<(), Refusal> {
    if room.is_some_and(|id| home.areas().get(id).is_none()) {
        return Err(Problem::NoRoom.into());
    }
    let everything = room.map_or_else(
        || json!({ "entity_id": "all" }),
        |id| json!({ "area_id": id }),
    );
    let (domain, service, data) = match what {
        Together::LightsOff => ("light", "turn_off", everything),
        Together::EverythingClosed => ("cover", "close_cover", everything),
        Together::BlindsDown => {
            let blinds = blinds(home, room);
            if blinds.is_empty() {
                // The page as it is now has no such button.
                return Err(Problem::OldPage.into());
            }
            ("cover", "close_cover", json!({ "entity_id": blinds }))
        }
    };
    let services = home.services();
    let call = services.call(domain, service, Some(data), None, false);
    match timeout(TIME_FOR_A_DEVICE, call).await {
        Ok(Ok(_)) => Ok(()),
        // The home has asked them all, and names those that have failed.
        Ok(Err(error @ HassError::Other(_))) => Err(Refusal::because(Problem::NotAll, &error)),
        Ok(Err(error)) => Err(Refusal::because(Problem::Hub, &error)),
        Err(_) => {
            let what = format!("{domain}.{service}");
            Err(Refusal::no_answer(Problem::NotAll, &what))
        }
    }
}

/// The ids of the blinds in `room`, or of all.
fn blinds(home: &Home, room: Option<&str>) -> Vec<String> {
    let view = View::of(home);
    let devices = view.home.entities().iter();
    let here = devices.filter(|device| room.is_none() || device.area.as_deref() == room);
    let kinds = Kinds::among(here, &view.states);
    kinds.blinds.iter().map(|blind| blind.id.clone()).collect()
}
