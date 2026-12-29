// SPDX-License-Identifier: Apache-2.0
//! What somebody asks for with a form of a page that has devices on it.
//!
//! Which page it is says what the form can be about: the home and a room have
//! the buttons of the tiles and those for everything of one kind, a device has
//! what can be set on it, and a device and a room have a name.

use crate::codes::Codes;
use crate::form::Form;
use crate::refusal::Refusal;
use crate::wish::Asked;
use crate::{action, names, together, wish};
use cave_home_hub::Home;
use cave_home_portal::page::Problem;
use cave_home_portal::serving::{Address, REMOVE_ROOM, RENAME, YES, field};
use cave_home_portal::together::Together;

/// What has come of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Done {
    /// Devices have been asked. They say themselves what they do then.
    Asked,
    /// Something has another name, or is in another room. The home does not say
    /// that to anybody.
    Named,
    /// A room is gone, and its page with it. The home does not say that either.
    Removed,
}

/// Do what `form` asks for on `page`. `codes` are those that the locks and alarms have had.
///
/// # Errors
/// Why it was not done.
pub async fn carry_out(
    home: &Home,
    codes: &Codes,
    page: &Address,
    form: &Form,
) -> Result<Done, Refusal> {
    let field = |name: &str| form.field(name).unwrap_or_default();
    let (device, word) = (field(field::ENTITY), field(field::ACTION));
    let (room, one_device) = match page {
        Address::Home => (None, None),
        Address::Room(id) => (Some(id.as_str()), None),
        Address::Device(id) => (None, Some(id.as_str())),
    };
    if word == RENAME {
        match (room, one_device) {
            (Some(id), _) => names::of_a_room(home, id, form)?,
            (_, Some(id)) => names::of_a_device(home, id, form)?,
            (None, None) => return Err(Problem::OldPage.into()),
        }
        return Ok(Done::Named);
    }
    if let (REMOVE_ROOM, Some(id)) = (word, room) {
        names::remove_room(home, id)?;
        return Ok(Done::Removed);
    }
    let is_sure = field(field::SURE) == YES;
    if one_device.is_some() {
        let asked = Asked {
            word,
            value: field(field::VALUE),
            other: field(field::OTHER),
            code: field(field::CODE),
            is_sure,
        };
        wish::carry_out(home, codes, device, &asked).await?;
    } else if let Some(what) = Together::from_word(word) {
        together::carry_out(home, room, what, &form.values(field::NAMED)).await?;
    } else {
        action::carry_out(home, device, word, is_sure).await?;
    }
    Ok(Done::Asked)
}
