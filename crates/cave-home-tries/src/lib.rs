// SPDX-License-Identifier: Apache-2.0
//! How often somebody may try, and how long somebody waits.
//!
//! What decides about that stands here, apart from what talks with people and
//! devices. It has no library, no clock, no file and no mutex.

#![forbid(unsafe_code)]

pub mod code;
#[allow(clippy::must_use_candidate)]
pub mod pauses;
