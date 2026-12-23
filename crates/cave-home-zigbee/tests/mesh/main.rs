// SPDX-License-Identifier: Apache-2.0
//! A Zigbee network on a stick that is written for these tests.

mod ash;
mod devices;
#[cfg(feature = "home")]
mod home;
mod network;
mod stick;
mod support;
mod trouble;
