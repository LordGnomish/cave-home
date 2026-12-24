// SPDX-License-Identifier: Apache-2.0
//! A Z-Wave stick that is not there, for the tests of cave-home.
//!
//! It speaks the Serial API over a socket as a stick of the 700 series does, and
//! can be slow, damaged, stuck or pulled out if a test wants that. It uses no
//! code of `cave-home-zwave`, so that a mistake there is not made here as well.

mod device;
mod frame;
mod secret;
mod stick;

pub use device::{ACCESS_CONTROL, AUTHENTICATED, Device, LEGACY, Oddity, Said, UNAUTHENTICATED};
pub use stick::{Air, Comeback, Fault, Manner, Stick, World};
