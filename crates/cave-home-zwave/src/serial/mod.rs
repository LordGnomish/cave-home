// SPDX-License-Identifier: Apache-2.0
//! The Serial API: how a home speaks to a Z-Wave stick of the 700 and 800
//! series.
//!
//! From the line upwards:
//! - [`frame`] — the frames, with their check values.
//! - [`link`] — acknowledgements, and what is sent again.
//! - [`talk`] — orders with their answers, and news.
//! - [`stick`] — what a stick is and what is in its network, and the commands of
//!   the devices.
//!
//! The line itself, a serial port or a socket, is `cave-home-stick-port`.
//!
//! The first two follow the "Serial API Host Application Programming Guide" of
//! Silicon Labs, version 8.1.0. The orders, what is in them, their order at the
//! start and how long a stick is given follow node-zwave-js 15.34.1 (MIT,
//! Copyright (c) 2018-2024 `AlCalzone`), packages `@zwave-js/serial` and
//! `zwave-js`.

pub mod frame;
pub mod link;
pub mod stick;
pub mod talk;

pub use cave_home_stick_port::Port;
pub use frame::Message;
pub use stick::{Cast, News, Outcome, Stick, StickInfo};
pub use talk::{Patience, StickError};
