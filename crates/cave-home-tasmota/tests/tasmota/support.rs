// SPDX-License-Identifier: Apache-2.0
//! A hub with one device in view.

use cave_home_tasmota::{Change, Device, DeviceTopic, FullTopic, Output, TopicError};

pub struct Hub {
    full_topic: FullTopic,
    pub device: Device,
}

impl Hub {
    /// A hub that knows nothing of the device yet but its topic.
    pub fn new(topic: &str) -> Result<Self, TopicError> {
        let full_topic = FullTopic::default();
        let device = Device::new(full_topic.clone(), DeviceTopic::new(topic)?);
        Ok(Self { full_topic, device })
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
