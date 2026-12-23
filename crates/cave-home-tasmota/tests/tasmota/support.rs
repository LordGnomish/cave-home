// SPDX-License-Identifier: Apache-2.0
//! A hub with one device in view, and a clock that the test moves.

use cave_home_tasmota::{Change, Device, DeviceTopic, FullTopic, Outgoing, Output, TopicError};
use std::time::{Duration, Instant};

pub struct Hub {
    full_topic: FullTopic,
    pub device: Device,
    now: Instant,
    /// How often it has asked something at this moment.
    questions: u32,
}

impl Hub {
    /// A hub that knows nothing of the device yet but its topic.
    pub fn new(topic: &str) -> Result<Self, TopicError> {
        Self::with_layout(FullTopic::default(), topic)
    }

    /// The same for devices that put their topics together differently.
    pub fn with_layout(full_topic: FullTopic, topic: &str) -> Result<Self, TopicError> {
        Ok(Self {
            device: Device::new(full_topic.clone(), DeviceTopic::new(topic)?),
            full_topic,
            now: Instant::now(),
            questions: 0,
        })
    }

    /// A hub that has just seen the device come online.
    pub fn with_online(topic: &str) -> Result<Self, TopicError> {
        let mut hub = Self::new(topic)?;
        hub.hears(&format!("tele/{topic}/LWT"), "Online")?;
        Ok(hub)
    }

    /// A message arrives as it is sent. What has changed.
    pub fn hears(
        &mut self,
        topic: &str,
        payload: impl AsRef<[u8]>,
    ) -> Result<Vec<Change>, TopicError> {
        let message = self.full_topic.incoming(topic, payload.as_ref(), false)?;
        Ok(self.device.receive(&message))
    }

    /// A message arrives that was kept for new subscribers.
    pub fn finds(
        &mut self,
        topic: &str,
        payload: impl AsRef<[u8]>,
    ) -> Result<Vec<Change>, TopicError> {
        let message = self.full_topic.incoming(topic, payload.as_ref(), true)?;
        Ok(self.device.receive(&message))
    }

    /// What the hub asks the device now.
    pub fn question(&mut self) -> Option<Outgoing> {
        let question = self.device.next_question(self.now)?;
        self.questions += 1;
        assert!(self.questions < 100, "it asks and asks: {question:?}");
        Some(question)
    }

    /// The same as (topic, payload).
    pub fn asks(&mut self) -> Option<(String, String)> {
        let Outgoing { topic, payload } = self.question()?;
        Some((topic, payload))
    }

    /// Time passes.
    pub fn waits(&mut self, duration: Duration) {
        self.now += duration;
        self.questions = 0;
    }

    /// How long it is until the next question if the device says nothing.
    pub fn pause(&self) -> Option<Duration> {
        let at = self.device.next_question_at()?;
        Some(at.saturating_duration_since(self.now))
    }

    /// Every output by its number, and whether it is on.
    pub fn outputs(&self) -> Vec<(u8, Option<bool>)> {
        self.device
            .outputs()
            .map(|output| (output.number(), self.device.is_on(output)))
            .collect()
    }
}

/// The output `number`.
pub fn output(number: u8) -> Result<Output, String> {
    Output::new(number).ok_or_else(|| format!("no device has an output {number}"))
}
