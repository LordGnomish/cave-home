// SPDX-License-Identifier: Apache-2.0
//! A binary sensor: a door that is open or not
//! (`components/mqtt/binary_sensor.py`).

use super::{Around, Kind, Look, NOTHING, heard};
use crate::classes;
use crate::fields::{Fields, Problem, needed};
use crate::template::{Said, Template};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct BinarySensor {
    class: Option<&'static str>,
    state_topic: String,
    template: Option<Template>,
    on: String,
    off: String,
    /// After this time the device is off without saying so.
    off_delay: Option<Duration>,
    is_on: Option<bool>,
    off_at: Option<Instant>,
    silence: Silence,
}

/// Whether something has said nothing for too long (`expire_after`).
#[derive(Clone)]
pub struct Silence {
    after: Option<Duration>,
    /// `None` when it has been silent for too long, or has said nothing yet.
    ends_at: Option<Instant>,
}

impl Silence {
    pub fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let seconds = fields.count("expire_after", 0)?.filter(|after| *after > 0);
        Ok(Self {
            after: seconds.map(|seconds| Duration::from_secs(seconds.into())),
            ends_at: None,
        })
    }

    /// Something was said.
    pub fn end(&mut self, now: Instant) {
        self.ends_at = self.after.map(|after| now + after);
    }

    pub const fn is_too_long(&self) -> bool {
        self.after.is_some() && self.ends_at.is_none()
    }

    pub const fn next_moment(&self) -> Option<Instant> {
        self.ends_at
    }

    pub fn pass(&mut self, now: Instant) {
        self.ends_at = self.ends_at.filter(|end| *end > now);
    }
}

impl Kind for BinarySensor {
    fn read(fields: Fields<'_>) -> Result<Self, Problem> {
        let delay = fields.count("off_delay", 0)?;
        Ok(Self {
            class: fields.one_of("device_class", &classes::BINARY_SENSOR)?,
            state_topic: needed("state_topic", fields.heard_on("state_topic")?)?,
            template: fields.template("value_template")?,
            on: fields.text_or("payload_on", "ON")?,
            off: fields.text_or("payload_off", "OFF")?,
            off_delay: delay.map(|seconds| Duration::from_secs(seconds.into())),
            is_on: None,
            off_at: None,
            silence: Silence::read(fields)?,
        })
    }

    fn topics(&self) -> Vec<(&str, u8)> {
        vec![(&self.state_topic, 0)]
    }

    fn hear(&mut self, _part: u8, said: &Said<'_>, around: &Around<'_>) -> Option<()> {
        self.silence.end(around.now);
        // It is there, whatever it says.
        let text = heard(self.template.as_ref(), said, around)
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_default();
        self.is_on = match &*text {
            text if text == self.on => Some(true),
            text if text == self.off => Some(false),
            NOTHING => None,
            _ => return Some(()),
        };
        let delay = self.off_delay.filter(|_| self.is_on == Some(true));
        self.off_at = delay.map(|delay| around.now + delay);
        Some(())
    }

    fn look(&self) -> Look {
        Look::new(self.is_on.map(|is_on| if is_on { "on" } else { "off" }))
            .with_some("device_class", self.class)
    }

    fn next_moment(&self) -> Option<Instant> {
        self.off_at
            .into_iter()
            .chain(self.silence.next_moment())
            .min()
    }

    fn pass(&mut self, now: Instant) {
        if self.off_at.is_some_and(|off_at| off_at <= now) {
            self.off_at = None;
            self.is_on = Some(false);
        }
        self.silence.pass(now);
    }

    fn is_silent(&self) -> bool {
        self.silence.is_too_long()
    }

    fn take_over(&mut self, before: &Self) {
        self.is_on = before.is_on;
        self.off_at = before.off_at;
    }
}
