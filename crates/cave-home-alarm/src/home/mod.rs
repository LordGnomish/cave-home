// SPDX-License-Identifier: Apache-2.0
//! The alarm of the house, in a running home ([`cave_home_hub`]).
//!
//! It has no box of its own: rules tell it that a window has opened, and rules
//! sound the siren when it is `triggered`. In between it knows whether somebody
//! has armed it, how long somebody who leaves or comes home has, and which code
//! disarms it. It is the platform `manual` of Home Assistant, with the same fields
//! in `configuration.yaml`, and it behaves as there.
//!
//! # What is different from Home Assistant
//!
//! ADR-040 has the same list as a table.
//!
//! - **After a start it is what it was.** There an alarm that sounded waits for its
//!   `delay_time` once more, and one that was armed a moment ago is `arming` again.
//!   Here everything goes on, and what was over while the home did not run is over:
//!   whoever left finds it armed. Only one that would have begun to sound does so
//!   now, because nobody has heard it. It is `pending` until the rules are there
//!   ([`Alarms::rules_are_there`]).
//! - **If nobody knows what it was, it is `unknown`** and not disarmed: when its file
//!   is damaged or gone. The log says so.
//! - **Arming does not silence it.** While it is `pending` or `triggered`, arming it
//!   needs the code also with `code_arm_required: false`.
//! - `alarm_trigger` for one that sounds already does nothing. There it is an error.
//!   So it is while somebody leaves for a way without a `trigger_time`; there it is
//!   `triggered` for an instant and armed at once.
//! - An alarm that `disarm_after_trigger` has disarmed can sound again. There it
//!   does not, until somebody has armed or disarmed it.
//! - One without a `code` is armed without one. There something has to be typed.
//! - While somebody leaves and arms it in another way, `previous_state` is what it
//!   really was before.
//! - Somebody who sets the clock changes nothing about the times.
//! - Wrong codes are looked at more slowly after some of them (`tries.rs`).
//! - There is no `code_template`.

mod config;
mod kept;
mod panel;
mod running;
mod tries;

pub use config::{Config, PLATFORM, SECTION};
pub use kept::FILE_NAME;
pub use running::Alarms;

use std::io;
use std::path::PathBuf;
use thiserror::Error;

/// Why there is no alarm.
#[derive(Debug, Error)]
pub enum AlarmsError {
    #[error("nobody can read how your alarms were, `{}`: {reason}", path.display())]
    Unreadable { path: PathBuf, reason: io::Error },
    #[error("a newer version of cave-home has written how your alarms are, `{}`", path.display())]
    Newer { path: PathBuf },
    #[error("the home has stopped")]
    Stopped,
    #[error("the alarms need a Tokio runtime")]
    NoRuntime,
}
