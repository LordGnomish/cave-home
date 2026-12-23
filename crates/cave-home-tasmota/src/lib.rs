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
