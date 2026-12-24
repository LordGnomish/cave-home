// SPDX-License-Identifier: Apache-2.0
//! A Zigbee stick that is not there, for tests: the other end of the serial link
//! and of EZSP on a socket of this computer, with a small network behind it.
//!
//! [`stick::Stick::new`] opens the socket. A hub connects to it as to a stick in
//! the network, and [`stick::Stick::with`] is the way to what the stick and its
//! devices know, and to what happens to them: one joins, is switched by hand, or
//! has no power.
//!
//! It is written from the same documents as `cave-home-zigbee`, and shares no code
//! with it, so that a mistake in one of them shows. No program that a household
//! runs contains it.

mod ash;
pub mod captured;
pub mod devices;
pub mod stick;
