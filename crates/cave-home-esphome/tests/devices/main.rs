// SPDX-License-Identifier: Apache-2.0
//! The devices of a household, over real connections on 127.0.0.1, and the
//! home they are in.
#![cfg(feature = "home")]

mod commands;
mod connection;
mod entities;
mod lights;
mod log;
mod many;
mod more;
mod node;
mod rules;
mod support;
