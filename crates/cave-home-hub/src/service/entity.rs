// SPDX-License-Identifier: Apache-2.0
//! An entity that is asked for something, and what it has said about itself.

use crate::ControlError;
use cave_home_automation::State;
use serde_json::Value;

/// An entity that a call is for, as it was when the call came.
///
/// What it can do and what it knows is in the attributes that its adapter has
/// reported. The functions here ask them, with the errors a person reads when
/// a call does not suit the device.
#[derive(Debug, Clone)]
pub struct Entity {
    /// Its entity id, `light.desk` say.
    pub id: String,
    /// Whose it is, and what it is called there: what its adapter has added it
    /// with ([`NewEntity`](crate::NewEntity)).
    pub platform: String,
    pub unique_id: String,
    pub state: State,
    /// Whether it last moved down (`_cover_is_last_toggle_direction_open`,
    /// `components/cover/__init__.py`).
    pub(crate) was_closing: bool,
}

impl Entity {
    /// Whether it is in `state`.
    #[must_use]
    pub fn is(&self, state: &str) -> bool {
        self.state.state == state
    }

    /// The number in the attribute `name`.
    #[must_use]
    pub fn number(&self, name: &str) -> Option<f64> {
        self.state.attributes.get(name)?.as_f64()
    }

    /// The words in the attribute `name`, a list. None if there is no list.
    #[must_use]
    pub fn words(&self, name: &str) -> Vec<&str> {
        let list = self.state.attributes.get(name).and_then(Value::as_array);
        let words = list.into_iter().flatten().filter_map(Value::as_str);
        words.collect()
    }

    /// Its `supported_features`, if it says what it can do.
    #[must_use]
    pub fn features(&self) -> Option<u32> {
        let features = self.state.attributes.get("supported_features")?.as_u64()?;
        u32::try_from(features).ok()
    }

    /// Whether it has said that it can do any of `features`.
    #[must_use]
    pub fn can(&self, features: u32) -> bool {
        self.features().is_some_and(|can| can & features != 0)
    }

    /// `word`, the field `name` of a call, if it is in the attribute `list`.
    ///
    /// # Errors
    /// It is not, or there is no such list.
    pub fn one_of(&self, list: &str, name: &str, word: &str) -> Result<String, ControlError> {
        let known = self.words(list);
        if known.contains(&word) {
            return Ok(word.to_owned());
        }
        Err(ControlError::Unsuitable(if known.is_empty() {
            format!("the device has no `{list}`")
        } else {
            let known = known.join("`, `");
            format!("the device takes `{known}` for `{name}`")
        }))
    }

    /// The same for an entity that does not have to say that it has such words:
    /// one without any cannot do it.
    pub(crate) fn one_of_any(
        &self,
        list: &str,
        name: &str,
        word: &str,
    ) -> Result<String, ControlError> {
        if self.words(list).is_empty() {
            return Err(ControlError::NotSupported);
        }
        self.one_of(list, name, word)
    }

    /// `value`, the field `name` of a call, if it is within the limits that are
    /// in the attributes `least` and `most`, or within the ones given here for
    /// an entity that does not say. An infinite one is none.
    ///
    /// # Errors
    /// It is beyond them.
    pub fn within(
        &self,
        name: &str,
        value: f64,
        least: (&str, f64),
        most: (&str, f64),
    ) -> Result<f64, ControlError> {
        let limit = |(attribute, usual)| self.number(attribute).unwrap_or(usual);
        let (least, most) = (limit(least), limit(most));
        if (least..=most).contains(&value) {
            return Ok(value);
        }
        let limits = match (least.is_finite(), most.is_finite()) {
            (false, _) => format!("at most {most}"),
            (_, false) => format!("at least {least}"),
            _ => format!("{least} to {most}"),
        };
        let why = format!("the device takes {limits} for `{name}`");
        Err(ControlError::Unsuitable(why))
    }
}
