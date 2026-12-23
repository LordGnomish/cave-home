// SPDX-License-Identifier: Apache-2.0
//! What a person can set on a device: a number, or one of several words
//! (`number.py` and `select.py`).

use super::numbers::{finite, number as as_number, text};
use super::{Message, set};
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

pub fn set_number(listed: &ListEntitiesNumberResponse, value: f64) -> Message {
    let command = NumberCommandRequest {
        key: listed.key,
        state: value as f32,
        device_id: listed.device_id,
    };
    command.body()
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

pub fn choose(listed: &ListEntitiesSelectResponse, option: &str) -> Message {
    let command = SelectCommandRequest {
        key: listed.key,
        state: option.to_owned(),
        device_id: listed.device_id,
    };
    command.body()
}
