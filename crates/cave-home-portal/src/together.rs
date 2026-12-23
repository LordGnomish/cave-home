// SPDX-License-Identifier: Apache-2.0
//! What is done to everything of one kind at once, in a room or in the whole
//! home: all lights off, all blinds down.
//!
//! A blind covers a window. What else closes, a door, a gate or a window, can
//! hurt somebody, and whoever says "all blinds" does not mean it. It has a word
//! of its own ([`Together::EverythingClosed`]), and the page asks before it
//! sends that.

use crate::area::{Domain, Entity};
use crate::control::{self, Control, Part};
use crate::viewmodel::EntityState;
use std::collections::HashMap;

/// Something a page can ask for that is for no device alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Together {
    /// All lights off.
    LightsOff,
    /// All blinds down, and nothing else that closes.
    BlindsDown,
    /// Everything closed that can close, the doors as well.
    EverythingClosed,
}

impl Together {
    /// All there is.
    pub const ALL: [Self; 3] = [Self::LightsOff, Self::BlindsDown, Self::EverythingClosed];

    /// The word for it in a form ([`crate::serving::field::ACTION`]).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::LightsOff => "lights_off",
            Self::BlindsDown => "blinds_down",
            Self::EverythingClosed => "everything_closed",
        }
    }

    /// What `word` from a form asks for, `None` if it is for one device or for
    /// nothing.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.word() == word)
    }
}

/// What covers a window, of the device classes of a cover in Home Assistant
/// (`homeassistant/components/cover/__init__.py`, `CoverDeviceClass`, release
/// 2026.5.2). The others are awning, damper, door, garage, gate and window.
const BLINDS: [&str; 4] = ["blind", "curtain", "shade", "shutter"];

/// Whether a cover is a blind. One that has not said what it is counts as one,
/// because most of these are.
#[must_use]
pub fn is_blind(state: &EntityState) -> bool {
    state
        .text("device_class")
        .is_none_or(|class| BLINDS.contains(&class))
}

/// What there is of each kind among some devices.
#[derive(Debug, Clone, Default)]
pub struct Kinds<'a> {
    /// The lights.
    pub lights: Vec<&'a Entity>,
    /// The blinds that can close.
    pub blinds: Vec<&'a Entity>,
    /// What else can close.
    pub doors: Vec<&'a Entity>,
}

impl<'a> Kinds<'a> {
    /// Those of `devices`. A cover without a state in `states` does not answer,
    /// and nobody knows what it can do.
    pub fn among(
        devices: impl IntoIterator<Item = &'a Entity>,
        states: &HashMap<String, EntityState>,
    ) -> Self {
        let mut kinds = Self::default();
        for device in devices {
            match (device.domain, states.get(&device.id)) {
                (Domain::Light, _) => kinds.lights.push(device),
                (Domain::Cover, Some(state)) if can_close(state) => {
                    if is_blind(state) {
                        kinds.blinds.push(device);
                    } else {
                        kinds.doors.push(device);
                    }
                }
                _ => {}
            }
        }
        kinds
    }

    /// Whether a button for all lights is worth its place: one lamp has its own.
    #[must_use]
    pub fn has_lights(&self) -> bool {
        self.lights.len() > 1
    }

    /// The same for the blinds. There is none for doors alone.
    #[must_use]
    pub fn has_blinds(&self) -> bool {
        !self.blinds.is_empty() && self.blinds.len() + self.doors.len() > 1
    }
}

fn can_close(state: &EntityState) -> bool {
    control::controls(Domain::Cover, state)
        .iter()
        .any(|one| matches!(one, Control::Move(Part::Cover, moves) if moves.close.is_some()))
}
