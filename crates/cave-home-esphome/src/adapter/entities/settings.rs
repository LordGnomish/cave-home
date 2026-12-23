// SPDX-License-Identifier: Apache-2.0
//! What a person can set on a device: a number, or one of several words
//! (`number.py` and `select.py`).

use super::numbers::{finite, number as as_number, text};
use super::{Message, set};
use crate::adapter::line::Refusal;
use crate::adapter::wish::SelectWish;
use crate::messages::{
    ListEntitiesNumberResponse, ListEntitiesSelectResponse, NumberCommandRequest,
    NumberStateResponse, Numbered, SelectCommandRequest, SelectStateResponse,
};
use cave_home_hub::Attributes;
use serde_json::json;

pub fn number(
    listed: &ListEntitiesNumberResponse,
    state: Option<&NumberStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    let mode = match listed.mode {
        1 => "box",
        2 => "slider",
        _ => "auto",
    };
    set(attributes, "mode", json!(mode));
    set(attributes, "min", as_number(listed.min_value));
    set(attributes, "max", as_number(listed.max_value));
    set(attributes, "step", as_number(listed.step));
    finite(state.filter(|is| !is.missing_state)?.state).map(text)
}

pub fn set_number(listed: &ListEntitiesNumberResponse, value: f64) -> Result<Message, Refusal> {
    let low = finite(listed.min_value).unwrap_or(f64::NEG_INFINITY);
    let high = finite(listed.max_value).unwrap_or(f64::INFINITY);
    if !(low..=high).contains(&value) {
        let why = format!("{value} is not between {low} and {high}");
        return Err(Refusal::Invalid(why));
    }
    let command = NumberCommandRequest {
        key: listed.key,
        state: value as f32,
        device_id: listed.device_id,
    };
    Ok(command.body())
}

pub fn select(
    listed: &ListEntitiesSelectResponse,
    state: Option<&SelectStateResponse>,
    attributes: &mut Attributes,
) -> Option<String> {
    set(attributes, "options", json!(listed.options));
    let option = &state.filter(|is| !is.missing_state)?.state;
    listed.options.contains(option).then(|| option.clone())
}

pub fn choose(
    listed: &ListEntitiesSelectResponse,
    state: Option<&SelectStateResponse>,
    wish: &SelectWish,
) -> Result<Message, Refusal> {
    let options = &listed.options;
    let last = options.len().checked_sub(1).ok_or(Refusal::NotSupported)?;
    let current = state.filter(|is| !is.missing_state);
    let place = current.map(|is| options.iter().position(|option| *option == is.state));
    let at = match (wish, place) {
        (SelectWish::Option(wanted), _) => {
            let place = options.iter().position(|option| option == wanted);
            place.ok_or_else(|| {
                let why = format!("`{wanted}` is none of: {}", options.join(", "));
                Refusal::Invalid(why)
            })?
        }
        // Without a current one, the next is the first and the one before it
        // the last.
        (SelectWish::First, _) | (SelectWish::Next(_), None) => 0,
        (SelectWish::Last, _) | (SelectWish::Previous(_), None) => last,
        (SelectWish::Next(is_cycle), Some(place)) => match place.unwrap_or_default() {
            at if at < last => at + 1,
            _ if *is_cycle => 0,
            _ => last,
        },
        (SelectWish::Previous(is_cycle), Some(place)) => match place.unwrap_or_default() {
            0 if *is_cycle => last,
            at => at.saturating_sub(1),
        },
    };
    let command = SelectCommandRequest {
        key: listed.key,
        state: options[at].clone(),
        device_id: listed.device_id,
    };
    Ok(command.body())
}
