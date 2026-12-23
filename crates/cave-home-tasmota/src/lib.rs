// SPDX-License-Identifier: Apache-2.0
//! What Tasmota devices say and understand over MQTT.
//!
//! Tasmota is a firmware for lamps, plugs and switches that talk to the home
//! and to nobody else. This crate knows its messages: whom one is from, what
//! it says, what to ask a device that is not known yet, and how to tell it to
//! do something. It speaks in topics and payloads and knows nothing of a
//! network, a broker or a clock of its own.
//!
//! Everything here is from the public documentation of Tasmota and from the
//! standards; the firmware was not read (ADR-036). `SOURCES.md` lists the
//! pages and what was taken from each, and what the documentation leaves open.
//!
//! # How a hub uses it
//!
//! It subscribes to [`FullTopic::filters`] and gives every message to the
//! [`Device`] it is from. After each message, and when it is
//! [time for it](Device::next_question_at), it asks for the
//! [next question](Device::next_question). Questions and
//! [commands](Device::command) are published without the retain flag.
//!
//! ```
//! use cave_home_tasmota::{Change, Command, Device, DeviceTopic, FullTopic, Outgoing, Output};
//! use std::collections::BTreeMap;
//! use std::time::Instant;
//!
//! #[derive(Default)]
//! struct Hub {
//!     full_topic: FullTopic,
//!     devices: BTreeMap<DeviceTopic, Device>,
//! }
//!
//! impl Hub {
//!     /// A message has arrived. What to publish now, if anything.
//!     fn hear(&mut self, topic: &str, payload: &[u8], retained: bool) -> Option<Outgoing> {
//!         let message = self.full_topic.incoming(topic, payload, retained).ok()?;
//!         let topic = message.device();
//!         if message.introduces_a_device() && !self.devices.contains_key(topic) {
//!             let device = Device::new(self.full_topic.clone(), topic.clone());
//!             self.devices.insert(topic.clone(), device);
//!         }
//!         let device = self.devices.get_mut(topic)?;
//!         for change in device.receive(&message) {
//!             match change {
//!                 Change::Ready => println!("{:?} is new: {:?}", device.address(), device.name()),
//!                 Change::Output(output) => println!("{output} is {:?}", device.is_on(output)),
//!                 _ => {}
//!             }
//!         }
//!         device.next_question(Instant::now())
//!     }
//! }
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut hub = Hub::default();
//! assert_eq!(hub.full_topic.filters(), ["stat/+/+", "tele/+/+"]);
//!
//! let question = hub.hear("tele/lamp/LWT", b"Online", true).ok_or("no question")?;
//! assert_eq!((&*question.topic, &*question.payload), ("cmnd/lamp/Status", "5"));
//!
//! hub.hear("stat/lamp/RESULT", br#"{"POWER":"OFF"}"#, false);
//! let lamp = &hub.devices[&DeviceTopic::new("lamp")?];
//! assert_eq!(lamp.is_on(Output::FIRST), Some(false));
//! let command = lamp.command(Command::Toggle(Output::FIRST))?;
//! assert_eq!((&*command.topic, &*command.payload), ("cmnd/lamp/POWER1", "2"));
//! # Ok(())
//! # }
//! ```
//!
//! # What the hub has to know
//!
//! - **Who a device is** is its [`address`](Device::address), not its topic.
//!   A device whose address turns up at another topic is the same device: the
//!   household has given it another topic. The one that came online last
//!   counts.
//! - **Two devices at one topic** are a [`Change::SharedTopic`]. They are
//!   noticed when both hear the question who is there. A device says that it
//!   is there before it listens, so that question comes once more behind all
//!   others. A hub that waits a moment after an `Online` that was not kept
//!   notices them earlier, and does not lose its first question.
//! - **What the broker has kept** is given to the device like everything else,
//!   marked as retained. It can be old, so it answers no question.
//! - **What a device is.** One with a [`light`](Device::light) is a light at
//!   one of its outputs. About all other outputs nothing is known but that
//!   they can be on and off; a plug, a lamp on a relay and the motor of a
//!   blind look the same.
//! - **Which devices there are.** The crate has a [`Device`] for each and no
//!   list of them. How many it takes in is up to the hub.

mod address;
mod command;
mod device;
mod light;
mod message;
mod output;
mod question;
mod report;
mod text;
mod topic;

pub use address::{MacAddress, NotAnAddress};
pub use command::{Command, CommandError};
pub use device::{Change, Device};
pub use light::{Color, Light, LightKind};
pub use message::{Incoming, Outgoing};
pub use output::Output;
pub use topic::{DeviceTopic, FullTopic, FullTopicError, TopicError};
