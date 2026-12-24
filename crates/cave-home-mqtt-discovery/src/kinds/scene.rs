// SPDX-License-Identifier: Apache-2.0
//! A scene that a device or a bridge keeps (`components/mqtt/scene.py`).

use super::{Around, Kind, Look, Told};
use crate::fields::{Fields, Problem, needed};
use crate::moments::{self, Digits};
use crate::wish::{AskError, Wish};

#[derive(Clone)]
pub struct Scene {
    command_topic: String,
    /// The word for it. Without one there is nothing to tell.
    word: Option<String>,
    /// When it was wanted last.
    wanted: Option<String>,
}

impl Kind for Scene {
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        Ok(Self {
            command_topic: needed("command_topic", fields.told_on("command_topic")?)?,
            word: fields.text("payload_on")?,
            wanted: None,
        })
    }

    fn look(&self) -> Look {
        Look::new(self.wanted.clone())
    }

    fn ask(&mut self, wish: &Wish, around: &Around<'_>) -> Result<Vec<Told>, AskError> {
        if *wish != Wish::Activate {
            return Err(AskError::NotSupported);
        }
        let word = self.word.clone().ok_or(AskError::NotSupported)?;
        self.wanted = moments::write_utc(around.time, Digits::AsNeeded);
        Ok(vec![(self.command_topic.clone(), word)])
    }
}
