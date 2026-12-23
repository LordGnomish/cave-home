// SPDX-License-Identifier: Apache-2.0
//! cave-home-hub — the running home.
//!
//! A home has one event bus and one state machine, those of
//! cave-home-automation, and the registries of devices, entities and areas of
//! cave-home-core (ADR-035). This crate starts them, keeps them together and
//! stops them, and has no network code: a device comes in through the adapter
//! of its family, a person through the Portal.
