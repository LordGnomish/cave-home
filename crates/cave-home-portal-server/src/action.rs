// SPDX-License-Identifier: Apache-2.0
//! What happens when somebody presses the button of a device.
//!
//! A button is a call of a service of the home, named as in Home Assistant. It
//! is done when the device has been asked, not when it has obeyed: what it
//! does then comes to the page as every other change does.
//!
//! What a form asks for is only done if the tile of the device has the button
//! at this moment. So a button on an old page does nothing when the device is
//! as wanted already, or has said that it cannot do that.

use crate::limits::{TIME_FOR_A_DEVICE, TIME_FOR_A_MOTOR};
use crate::refusal::Refusal;
use crate::view;
use cave_home_hub::{Home, State};
use cave_home_portal::area::{Domain, Entity};
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::page::Problem;
use cave_home_portal::viewmodel::{self, ActionKind, EntityState};
use serde_json::{Value, json};
use tokio::time::timeout;

/// Do what `word` says with the device `id`: both come from a form.
///
/// # Errors
/// Why it was not done. Without a reason for the log the home was not asked for
/// it either.
pub async fn carry_out(home: &Home, id: &str, word: &str, is_sure: bool) -> Result<(), Refusal> {
    let state = home.states().get(id).ok_or(Problem::NoDevice)?;
    let (device, reported) = view::tile(home, &state).ok_or(Problem::NoDevice)?;
    if is_silent(&device, &reported) {
        return Err(Problem::SilentDevice.into());
    }
    let wanted = ActionKind::from_word(word).ok_or(Problem::OldPage)?;
    if is_under_way(wanted, &state.state) || is_so(wanted, &state) {
        return Ok(());
    }
    let next = viewmodel::next_actions(device.domain, &reported);
    if !next.contains(&wanted) {
        // When the opposite is next the device is as wanted already: somebody
        // was faster, or has pressed twice.
        let is_done = opposite(wanted).is_some_and(|kind| next.contains(&kind));
        return if is_done {
            Ok(())
        } else {
            Err(Problem::OldPage.into())
        };
    }
    let tile = viewmodel::tile(&device, &reported, Lang::En);
    if !tile.actions.iter().any(|action| action.kind == wanted) {
        return Err(Problem::OldPage.into());
    }
    if viewmodel::asks_first(device.domain, &reported, wanted) && !is_sure {
        return Err(Problem::AskFirst.into());
    }
    let data = json!({ "entity_id": device.id });
    call(home, &state.domain, service(wanted), data, &device.id).await
}

/// Ask the device `id` for a service of its `domain`, which gets `data`.
///
/// # Errors
/// Why it was not asked: [`Problem::SilentDevice`], [`Problem::NotPossible`] or
/// [`Problem::Hub`].
pub async fn call(
    home: &Home,
    domain: &str,
    service: &str,
    data: Value,
    id: &str,
) -> Result<(), Refusal> {
    let services = home.services();
    let call = services.call(domain, service, Some(data), None, false);
    let time = if view::kind(id).is_some_and(Domain::takes_its_time) {
        TIME_FOR_A_MOTOR
    } else {
        TIME_FOR_A_DEVICE
    };
    match timeout(time, call).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => Err(Refusal::of_a_device(id, &error)),
        Err(_) => Err(Refusal::no_answer(Problem::SilentDevice, id, time)),
    }
}

/// Whether nobody knows how `device` is, and its tile has no button.
pub fn is_silent(device: &Entity, reported: &EntityState) -> bool {
    let tile = viewmodel::tile(device, reported, Lang::En);
    tile.status == Phrase::Unavailable.text(Lang::En)
}

/// The service behind a button, in the domain of its device.
pub const fn service(kind: ActionKind) -> &'static str {
    match kind {
        ActionKind::TurnOn | ActionKind::Run => "turn_on",
        ActionKind::TurnOff => "turn_off",
        ActionKind::Open => "open_cover",
        ActionKind::Close => "close_cover",
        ActionKind::Lock => "lock",
        ActionKind::Unlock => "unlock",
        ActionKind::Play => "media_play",
        ActionKind::Pause => "media_pause",
        ActionKind::Stop => "media_stop",
        ActionKind::Next => "media_next_track",
        ActionKind::Previous => "media_previous_track",
        ActionKind::Disarm => "alarm_disarm",
        ActionKind::ArmAway => "alarm_arm_away",
        ActionKind::ArmHome => "alarm_arm_home",
        ActionKind::ArmNight => "alarm_arm_night",
        ActionKind::ArmVacation => "alarm_arm_vacation",
        ActionKind::ArmCustom => "alarm_arm_custom_bypass",
    }
}

/// What is next when `kind` has been done.
const fn opposite(kind: ActionKind) -> Option<ActionKind> {
    match kind {
        ActionKind::TurnOn => Some(ActionKind::TurnOff),
        ActionKind::TurnOff => Some(ActionKind::TurnOn),
        ActionKind::Open => Some(ActionKind::Close),
        ActionKind::Close => Some(ActionKind::Open),
        ActionKind::Lock => Some(ActionKind::Unlock),
        ActionKind::Unlock => Some(ActionKind::Lock),
        ActionKind::Play => Some(ActionKind::Pause),
        ActionKind::Pause => Some(ActionKind::Play),
        ActionKind::Run
        | ActionKind::Stop
        | ActionKind::Next
        | ActionKind::Previous
        | ActionKind::Disarm
        | ActionKind::ArmAway
        | ActionKind::ArmHome
        | ActionKind::ArmNight
        | ActionKind::ArmVacation
        | ActionKind::ArmCustom => None,
    }
}

/// Whether a lock in `state` is doing what `kind` asks for, in the words of Home
/// Assistant. Its tile has no button then. A door or a blind on its way has the
/// one that sends it back.
fn is_under_way(kind: ActionKind, state: &str) -> bool {
    match kind {
        ActionKind::Lock => state == "locking",
        // A lock that opens the door as well is unlocked by that.
        ActionKind::Unlock => ["unlocking", "opening"].contains(&state),
        _ => false,
    }
}

/// Whether an `alarm` is off or on as `kind` asks for, or will be when everybody has
/// left: somebody else was faster. Nobody looks at the code then.
fn is_so(kind: ActionKind, alarm: &State) -> bool {
    let next = || alarm.attributes.get("next_state")?.as_str();
    let state = match &*alarm.state {
        "arming" => next().unwrap_or_default(),
        state => state,
    };
    let is_off = kind == ActionKind::Disarm && state == "disarmed";
    let is_on = |way| state.strip_prefix("armed_") == Some(way);
    is_off || service(kind).strip_prefix("alarm_arm_").is_some_and(is_on)
}

#[cfg(test)]
mod tests {
    use super::{carry_out, service};
    use crate::limits::{TIME_FOR_A_DEVICE, TIME_FOR_A_MOTOR};
    use crate::refusal::Refusal;
    use crate::testing::{Hub, TestResult};
    use crate::view;
    use cave_home_portal::area::Domain;
    use cave_home_portal::page::Problem;
    use cave_home_portal::viewmodel::{EntityState, next_actions};
    use std::collections::HashSet;
    use tokio::time::Instant;

    /// A lock says that it has unlocked when its bolt has moved, and not before.
    #[tokio::test(start_paused = true)]
    async fn what_has_a_motor_may_take_its_time() -> TestResult {
        let hub = Hub::new()?;
        for (domain, state, word, time) in [
            ("light", "off", "turn_on", TIME_FOR_A_DEVICE),
            ("lock", "locked", "unlock", TIME_FOR_A_MOTOR),
            ("lock", "unlocked", "lock", TIME_FOR_A_MOTOR),
            ("cover", "closed", "open", TIME_FOR_A_MOTOR),
            ("scene", "unknown", "run", TIME_FOR_A_MOTOR),
        ] {
            let id = hub.add_silent(domain, word, state)?;
            let begun = Instant::now();
            let done = carry_out(&hub.home, &id, word, true).await;
            assert_eq!(begun.elapsed(), time, "{id}");
            let seconds = time.as_secs();
            let refusal = Refusal {
                problem: Problem::SilentDevice,
                reason: Some(format!("{id}: no answer within {seconds} seconds")),
            };
            assert_eq!(done, Err(refusal));
        }
        Ok(())
    }

    /// A part of the home that has yet to be written cannot be asked for
    /// anything, and a button for it would be there for nobody.
    #[tokio::test]
    async fn the_home_has_a_service_for_every_button() -> TestResult {
        let hub = Hub::new()?;
        let services = hub.home.services();
        let mut kinds = HashSet::new();
        for name in [
            "light",
            "switch",
            "fan",
            "lock",
            "cover",
            "climate",
            "camera",
            "sensor",
            "binary_sensor",
            "scene",
            "media_player",
            "alarm_control_panel",
        ] {
            let domain = view::kind(&format!("{name}.x")).ok_or("no such kind")?;
            kinds.insert(domain);
            for state in [
                "on",
                "off",
                "open",
                "closed",
                "locked",
                "unlocked",
                "jammed",
                "playing",
                "paused",
                "disarmed",
                "armed_away",
            ] {
                let state = EntityState::on_off(state)
                    .with_number("current_temperature", 20.0)
                    .with_number("supported_features", 63.0);
                for kind in next_actions(domain, &state) {
                    let service = service(kind);
                    assert!(services.has_service(name, service), "{name}.{service}");
                }
            }
        }
        assert_eq!(kinds, HashSet::from(Domain::ALL));
        Ok(())
    }
}
