// SPDX-License-Identifier: Apache-2.0
//! What one device, one person and one topic can have of the hub.

use super::board::Room;
use std::time::Duration;

/// The bytes of messages a topic keeps.
const KEPT_BYTES: usize = 1024 * 1024;

/// Limits, so that no device takes the hub away from the others. The default
/// ones are for a home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Connections at the same time.
    pub connections: usize,
    /// Connections at the same time from one address. Everybody behind one
    /// proxy has one address.
    pub connections_of_one: usize,
    /// How many times one account, or one address without an account, can
    /// listen at the same time.
    pub streams_of_one: usize,
    /// Requests of one account, or of one address without an account, one
    /// after the other. After that there is one every five seconds.
    pub requests: u32,
    /// Wrong sign-ins from one address. After that there is one every minute.
    pub wrong_sign_ins: u32,
    /// How long the hub waits for the next word of a request, and for a device
    /// that does not read what it asked for.
    pub patience: Duration,
    /// After which pause a device that listens hears that the hub is there. One
    /// that does not confirm it for as long again is gone, and its place is free.
    pub keepalive: Duration,
    /// The messages a topic keeps. They are gone after twelve hours as well,
    /// and when there is more than 1 MiB of them.
    pub kept_messages: usize,
    /// The messages of a topic that wait for their time.
    pub waiting_messages: usize,
    /// How long another server has for a message. After a try it has twice as long,
    /// and after another one four times, unless a new message comes meanwhile. A
    /// mail server has four times as long before the letter.
    pub delivery_patience: Duration,
    /// The pause after a message that another server has not taken. Each
    /// further one is twice as long, up to ten minutes.
    pub first_pause: Duration,
    /// How long a message waits for the picture of a camera. After that it goes
    /// out without one.
    pub picture_patience: Duration,
    /// How long a picture can be fetched.
    pub picture_kept: Duration,
    /// The bytes of all pictures together. The oldest makes room for a new one,
    /// and one alone can have a quarter.
    pub picture_bytes: usize,
    /// How long after its message a button that asks again works.
    pub asks_again_for: Duration,
    /// How long the second button of one that asks again works.
    pub asked_again_for: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connections: 256,
            connections_of_one: 32,
            streams_of_one: 30,
            requests: 60,
            wrong_sign_ins: 30,
            patience: Duration::from_secs(15),
            keepalive: Duration::from_secs(45),
            kept_messages: 500,
            waiting_messages: 50,
            delivery_patience: Duration::from_secs(20),
            first_pause: Duration::from_secs(5),
            picture_patience: Duration::from_secs(5),
            picture_kept: Duration::from_secs(3 * 60 * 60),
            picture_bytes: 32 * 1024 * 1024,
            asks_again_for: Duration::from_secs(10 * 60),
            asked_again_for: Duration::from_secs(2 * 60),
        }
    }
}

impl Limits {
    pub(super) const fn room(&self) -> Room {
        Room {
            messages: self.kept_messages,
            bytes: KEPT_BYTES,
            waiting: self.waiting_messages,
        }
    }
}
