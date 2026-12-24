// SPDX-License-Identifier: Apache-2.0
//! What talks to phones, disks, other servers and the home.

mod accounts;
mod actions;
mod answers;
mod board;
mod journal;
mod limits;
mod message;
mod notifications;
mod pictures;
mod post;
mod secrets;
mod server;
mod services;
mod settings;
mod times;
mod ways;
mod yaml;

use std::time::{SystemTime, UNIX_EPOCH};

pub use accounts::{AccountsError, FILE_NAME as ACCOUNTS_FILE, NOTE_NAME as SIGN_IN_FILE, SignIn};
pub use limits::Limits;
pub use notifications::{Notifications, NotifyError};
pub use pictures::TakePicture;
pub use post::FILE_NAME as MESSAGES_FILE;
pub use settings::{
    FILE_NAME as SETTINGS_FILE, Problem, SECRETS_NAME as SECRETS_FILE, Settings, SettingsError,
};

/// How long a message is kept after it was delivered, in seconds.
const KEPT_FOR: u64 = 12 * 60 * 60;

/// The bytes of the longest text of a message, and of its title.
const LONGEST_MESSAGE: usize = 4096;
const LONGEST_TITLE: usize = 1024;

/// The time, in seconds since 1970.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}
