// SPDX-License-Identifier: Apache-2.0
//! What happens when somebody presses the button for all lights or all blinds
//! of a room, or of the home.
//!
//! "All lights" is one call of a service of the home, for a room or for
//! everything. "All blinds" is one for each of them, all at the same time: a
//! door is in the same room and must not move, and a blind that the home has no
//! way to ask keeps no other open. What may be a door closes only when it had
//! its name in the question that somebody has answered.

use crate::action;
use crate::limits::TIME_FOR_A_DEVICE;
use crate::refusal::Refusal;
use crate::view::View;
use cave_home_hub::{HassError, Home};
use cave_home_portal::page::Problem;
use cave_home_portal::together::{Kinds, Together};
use serde_json::json;
use tokio::task::JoinSet;
use tokio::time::timeout;

/// Do `what` in the room `room`, or with `None` in all of the home. `named` are
/// the ids in the question that somebody has answered.
///
/// # Errors
/// [`Problem::NoRoom`]; [`Problem::OldPage`] when the page has no such button
/// (any more); and [`Problem::NotAll`] when some of the devices have not done
/// it. The others have.
pub async fn carry_out(
    home: &Home,
    room: Option<&str>,
    what: Together,
    named: &[&str],
) -> Result<(), Refusal> {
    if room.is_some_and(|id| home.areas().get(id).is_none()) {
        return Err(Problem::NoRoom.into());
    }
    match what {
        Together::LightsOff => lights_off(home, room).await,
        Together::BlindsDown => close(home, room, &[]).await,
        Together::EverythingClosed if named.is_empty() => Err(Problem::OldPage.into()),
        Together::EverythingClosed => close(home, room, named).await,
    }
}

async fn lights_off(home: &Home, room: Option<&str>) -> Result<(), Refusal> {
    let everything = room.map_or_else(
        || json!({ "entity_id": "all" }),
        |id| json!({ "area_id": id }),
    );
    let services = home.services();
    let call = services.call("light", "turn_off", Some(everything), None, false);
    match timeout(TIME_FOR_A_DEVICE, call).await {
        Ok(Ok(_)) => Ok(()),
        // The home has asked them all, and names those that have failed.
        Ok(Err(error @ HassError::Other(_))) => Err(Refusal::because(Problem::NotAll, &error)),
        Ok(Err(error)) => Err(Refusal::because(Problem::Hub, &error)),
        Err(_) => Err(Refusal::no_answer(
            Problem::NotAll,
            "light.turn_off",
            TIME_FOR_A_DEVICE,
        )),
    }
}

/// Close the blinds in `room`, or all there are, and what else is `named`.
async fn close(home: &Home, room: Option<&str>, named: &[&str]) -> Result<(), Refusal> {
    let ids = to_close(home, room, named);
    // Something that was named is gone, or cannot be reached any more.
    let is_missing = |id: &&str| !ids.iter().any(|one| one == id);
    let mut is_done = !named.iter().any(is_missing);
    if ids.is_empty() && is_done {
        return Err(Problem::OldPage.into());
    }
    let mut calls = JoinSet::new();
    for id in ids {
        let home = home.clone();
        calls.spawn(async move {
            let data = json!({ "entity_id": id });
            action::call(&home, "cover", "close_cover", data, &id).await
        });
    }
    let mut reasons = Vec::new();
    while let Some(answer) = calls.join_next().await {
        // A call that has broken off has closed nothing either.
        let refused = answer.map_or_else(|_| Some(Problem::Hub.into()), Result::err);
        if let Some(Refusal { reason, .. }) = refused {
            is_done = false;
            reasons.extend(reason);
        }
    }
    if is_done {
        return Ok(());
    }
    reasons.sort_unstable();
    Err(Refusal {
        problem: Problem::NotAll,
        reason: (!reasons.is_empty()).then(|| reasons.join("; ")),
    })
}

/// The ids of the blinds in `room`, or of all, and of what else is there and
/// `named`.
fn to_close(home: &Home, room: Option<&str>, named: &[&str]) -> Vec<String> {
    let view = View::of(home);
    let devices = view.home.entities().iter();
    let here = devices.filter(|device| room.is_none() || device.area.as_deref() == room);
    let kinds = Kinds::among(here, &view.states);
    let mut others = kinds.others;
    others.retain(|other| named.contains(&&*other.id));
    let both = kinds.blinds.iter().chain(&others);
    both.map(|device| device.id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::carry_out;
    use crate::limits::TIME_FOR_A_MOTOR;
    use crate::refusal::Refusal;
    use crate::testing::{Hub, TestResult};
    use cave_home_portal::page::Problem;
    use cave_home_portal::together::Together;
    use serde_json::json;
    use tokio::time::Instant;

    /// One after the other they would take longer than the page waits for an
    /// answer.
    #[tokio::test(start_paused = true)]
    async fn all_blinds_are_asked_at_the_same_time() -> TestResult {
        let hub = Hub::new()?;
        for name in ["One", "Two", "Three"] {
            let id = hub.add_silent("cover", name, "open")?;
            let says = json!({ "device_class": "blind" });
            hub.home
                .report(&id, "open", serde_json::from_value(says)?)?;
        }
        let begun = Instant::now();
        let answer = carry_out(&hub.home, None, Together::BlindsDown, &[]).await;
        assert_eq!(begun.elapsed(), TIME_FOR_A_MOTOR);
        let reasons = ["one", "three", "two"]
            .map(|name| format!("cover.{name}: no answer within 40 seconds"))
            .join("; ");
        let refusal = Refusal {
            problem: Problem::NotAll,
            reason: Some(reasons),
        };
        assert_eq!(answer, Err(refusal));
        Ok(())
    }

    /// The log says the same every time, whoever is the first to refuse.
    #[tokio::test(start_paused = true)]
    async fn the_reasons_are_in_the_order_of_the_devices() -> TestResult {
        let hub = Hub::new()?;
        let slow = hub.add_silent("cover", "Attic", "open")?;
        let fast = hub.add_mute("cover", "Bath", "open")?;
        for id in [slow, fast] {
            let says = json!({ "device_class": "blind" });
            hub.home
                .report(&id, "open", serde_json::from_value(says)?)?;
        }
        let answer = carry_out(&hub.home, None, Together::BlindsDown, &[]).await;
        let reasons = "cover.attic: no answer within 40 seconds; \
                       cover.bath: the device cannot do that";
        let reason = answer.err().and_then(|refusal| refusal.reason);
        assert_eq!(reason.as_deref(), Some(reasons));
        Ok(())
    }
}
