// SPDX-License-Identifier: Apache-2.0
//! cave-home-groups — several things of a home as one.
//!
//! All lamps downstairs, whether any window is open, the warmest of three rooms,
//! everybody who gets a message: a group is a thing of its own with an id, which
//! says what its members are together, and passes on to them what it is asked
//! for. Groups are written as in the `configuration.yaml` of Home Assistant and
//! behave as they do there; `parity.manifest.toml` says in which release.
//!
//! # What there is
//!
//! | in the file | what it is |
//! |---|---|
//! | `group:` | things of any kind, together `on` or `off`, `home` or `not_home`, `open` or `closed` |
//! | `light:` and others with `platform: group` | a lamp, a plug, a blind, a fan, a lock, a player, a valve, a button, an event, something that is on or off |
//! | `sensor:` with `platform: group` | the least, the most, the mean, the sum of several numbers, and six others |
//! | `notify:` with `platform: group` | an action that writes to several people |
//!
//! `calendar:` with `platform: group` is a part of cave-home-calendar.
//!
//! `group.set` and `group.remove` make and change groups of the first kind while
//! the home runs. What they have done ends with the home.
//!
//! # How a group asks its members
//!
//! With the service of their kind, each of them once, also if it is in two groups
//! that are both in this one. A call for a group of the first kind, or of locks, is
//! one for its members ([`cave_home_hub`] finds that out): `light.turn_on` for
//! `group.downstairs` is for the lamps in it.
//!
//! # What is different from Home Assistant
//!
//! - A group cannot be in itself, also not through others, and there are at most
//!   twenty in one another. There a call for one like that is an error, or as
//!   soon as there are some eighty.
//! - A member that cannot do what the group is asked for is left out. There the
//!   whole call is an error in some cases.
//! - `media_player.volume_up` makes each player louder from where it is. There
//!   all of them get the same volume.
//! - A group of people, locks or blinds is `unknown` as long as none of them says
//!   anything. There everybody is away then, and every door locked. One of people
//!   is so also as long as somebody who is followed was not seen yet and nobody
//!   else is at home.
//! - A group for messages does not take the place of an action that is there
//!   already, and one that writes to itself is a mistake.
//! - After a start a button and an event are `unknown` until something happens.
//! - A state has no context of whoever has changed the member.

mod asks;
mod combine;
mod config;
mod messages;
mod nested;
mod running;

pub use config::{Config, PLATFORM, platform, sections};
pub use running::Groups;
