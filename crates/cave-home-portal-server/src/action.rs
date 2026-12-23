// SPDX-License-Identifier: Apache-2.0
//! What happens when somebody presses the button of a device.
//!
//! A button is a call of a service of the home, named as in Home Assistant. It
//! is done when the device has been asked, not when it has obeyed: what it
//! does then comes to the page as every other change does.
//!
//! What a form asks for is only done if the tile of the device has the button
//! at this moment. So a button on an old page does nothing when the device is
//! as wanted already.

use crate::limits::TIME_FOR_A_DEVICE;
use crate::view;
use cave_home_hub::{ControlError, HassError, Home};
use cave_home_portal::area::Entity;
use cave_home_portal::label::{Lang, Phrase};
use cave_home_portal::page::Problem;
use cave_home_portal::viewmodel::{self, ActionKind, EntityState};
use serde_json::{Value, json};
use tokio::time::timeout;

/// Do what `word` says with the device `id`: both come from a form.
///
/// # Errors
/// What a person reads about it. Except after [`Problem::SilentDevice`] and
/// [`Problem::Hub`] the device has not been asked.
pub async fn carry_out(home: &Home, id: &str, word: &str) -> Result<(), Problem> {
    let state = home.states().get(id).ok_or(Problem::NoDevice)?;
    let (device, reported) = view::tile(&state).ok_or(Problem::NoDevice)?;
    if is_silent(&device, &reported) {
        return Err(Problem::SilentDevice);
    }
    let tile = viewmodel::tile(&device, &reported, Lang::En);
    let wanted = ActionKind::from_word(word).ok_or(Problem::OldPage)?;
    if is_under_way(wanted, &state.state) {
        return Ok(());
    }
    let has = |kind| tile.actions.iter().any(|action| action.kind == kind);
    if !has(wanted) {
        // With the button for the opposite the device is as wanted already:
        // somebody was faster, or has pressed twice.
        let is_done = opposite(wanted).is_some_and(has);
        return is_done.then_some(()).ok_or(Problem::OldPage);
    }
    let data = json!({ "entity_id": device.id });
    call(home, &state.domain, service(wanted), data, &device.id).await
}

/// Ask the device `id` for a service of its `domain`, which gets `data`.
///
/// # Errors
/// [`Problem::SilentDevice`] and [`Problem::Hub`]
pub async fn call(
    home: &Home,
    domain: &str,
    service: &str,
    data: Value,
    id: &str,
) -> Result<(), Problem> {
    let services = home.services();
    let call = services.call(domain, service, Some(data), None, false);
    match timeout(TIME_FOR_A_DEVICE, call).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) if is_out_of_reach(&error, id) => Err(Problem::SilentDevice),
        Ok(Err(_)) => Err(Problem::Hub),
        Err(_) => Err(Problem::SilentDevice),
    }
}

/// Whether nobody knows how `device` is, and its tile has no button.
pub fn is_silent(device: &Entity, reported: &EntityState) -> bool {
    let tile = viewmodel::tile(device, reported, Lang::En);
    tile.status == Phrase::Unavailable.text(Lang::En)
}

/// The service behind a button, in the domain of its device.
const fn service(kind: ActionKind) -> &'static str {
    match kind {
        ActionKind::TurnOn | ActionKind::Run => "turn_on",
        ActionKind::TurnOff => "turn_off",
        ActionKind::Open => "open_cover",
        ActionKind::Close => "close_cover",
        ActionKind::Lock => "lock",
        ActionKind::Unlock => "unlock",
    }
}

/// The button a tile has when `kind` has been done.
const fn opposite(kind: ActionKind) -> Option<ActionKind> {
    match kind {
        ActionKind::TurnOn => Some(ActionKind::TurnOff),
        ActionKind::TurnOff => Some(ActionKind::TurnOn),
        ActionKind::Open => Some(ActionKind::Close),
        ActionKind::Close => Some(ActionKind::Open),
        ActionKind::Lock => Some(ActionKind::Unlock),
        ActionKind::Unlock => Some(ActionKind::Lock),
        ActionKind::Run => None,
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
        ActionKind::Open
        | ActionKind::Close
        | ActionKind::TurnOn
        | ActionKind::TurnOff
        | ActionKind::Run => false,
    }
}

/// Whether `error` says that there is no way to the device `id`. A service of
/// the home returns the error of the device as text, behind its id.
fn is_out_of_reach(error: &HassError, id: &str) -> bool {
    let without_a_reason = ControlError::Unreachable(String::new());
    let text = format!("{id}: {without_a_reason}");
    matches!(error, HassError::Other(message) if message.starts_with(&text))
}
