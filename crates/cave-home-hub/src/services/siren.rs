// SPDX-License-Identifier: Apache-2.0
//! `siren.turn_on` with a `tone`, a `duration` in seconds and a `volume_level`
//! from 0 to 1, `turn_off` and `toggle` (`components/siren/services.py`).
//!
//! What a siren has not said it can do is left out. A tone it does not have is
//! an error.

use super::{Choose, Kind, Service, always, plain};
use crate::command::Siren;
use crate::feature::siren::{DURATION, TONES, TURN_OFF, TURN_ON, VOLUME_SET};
use crate::service::{Entity, Field, Fields};
use crate::{Command, ControlError};
use serde_json::Value;
use std::time::Duration;

pub const SIREN: Kind = Kind {
    domain: "siren",
    features: |_| 0,
    services: &[
        Service {
            name: "turn_on",
            takes: &[&["tone", "duration", "volume_level"]],
            needs: &[TURN_ON],
            read: on,
        },
        plain("turn_off", &[TURN_OFF], |_| {
            Ok(always(Command::Siren(Siren::Off)))
        }),
        plain("toggle", &[TURN_ON | TURN_OFF], |_| {
            Ok(Box::new(|siren| {
                let command = if siren.is("on") { Siren::Off } else { ON };
                Ok(Command::Siren(command))
            }))
        }),
    ],
};

/// On, as the siren likes.
const ON: Siren = Siren::On {
    tone: None,
    duration: None,
    volume: None,
};

/// `process_turn_on_params`.
fn on(fields: Fields<'_>) -> Result<Choose, String> {
    let tone = fields.get("tone").map(Field::text).transpose()?;
    let duration = fields.get("duration").map(|field| {
        let seconds = u64::try_from(field.whole()?);
        let duration = seconds.map(Duration::from_secs);
        duration.map_err(|_| field.takes("0 or more"))
    });
    let duration = duration.transpose()?;
    let volume = fields.get("volume_level");
    let volume = volume.map(|field| field.number_in(0.0..=1.0)).transpose()?;
    Ok(Box::new(move |siren| {
        let tone = tone.as_deref().filter(|_| siren.can(TONES));
        Ok(Command::Siren(Siren::On {
            tone: tone.map(|tone| one_of_its_tones(siren, tone)).transpose()?,
            duration: duration.filter(|_| siren.can(DURATION)),
            volume: volume.filter(|_| siren.can(VOLUME_SET)),
        }))
    }))
}

/// The tone of `siren` that somebody calls `wanted`, by the name or the number
/// it has. If it has both, that is the number.
fn one_of_its_tones(siren: &Entity, wanted: &str) -> Result<String, ControlError> {
    let called = |value: &Value| match value {
        Value::String(name) => Some(name.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    };
    // Each with what it is called besides.
    let known: Vec<(String, Option<String>)> = match siren.state.attributes.get("available_tones") {
        Some(Value::Array(tones)) => {
            let tones = tones.iter().filter_map(called);
            tones.map(|tone| (tone, None)).collect()
        }
        Some(Value::Object(tones)) => {
            let tones = tones.iter();
            tones
                .map(|(tone, name)| (tone.clone(), called(name)))
                .collect()
        }
        _ => Vec::new(),
    };
    // `07` is a number as well.
    let number = wanted
        .trim()
        .parse::<i64>()
        .map(|number| number.to_string());
    let is_it = |tone: &str| tone == wanted || number.as_deref() == Ok(tone);
    let found = known
        .iter()
        .find(|(tone, name)| is_it(tone) || name.as_deref().is_some_and(is_it));
    if let Some((tone, _)) = found {
        return Ok(tone.clone());
    }
    Err(ControlError::Unsuitable(if known.is_empty() {
        "the device has no `available_tones`".to_owned()
    } else {
        let names = known.into_iter().map(|(tone, name)| name.unwrap_or(tone));
        let names = names.collect::<Vec<_>>().join("`, `");
        format!("the device takes `{names}` for `tone`")
    }))
}
