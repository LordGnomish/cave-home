// SPDX-License-Identifier: Apache-2.0
//! cave-home-backup — copies of a home, and the way back from one.
//!
//! A home is a folder with files. [`Backup`] makes a copy of it on a USB stick
//! or the drive of another computer while the home goes on, and [`Restore`]
//! makes a home of a copy again: all of it or nothing.
//!
//! - A copy is one file, a `tar` archive that is encrypted in the `age` format.
//!   With the key on the paper and the tools `age` and `tar` it can be opened
//!   without this program. The hub has only the half of the key that locks.
//! - What fits together in the home does so in the copy. See [`Part`] for what
//!   has to do something for that.
//! - A copy has its name only after it was read again from the disk and found
//!   whole. Until then those that were there are not touched.
//! - [`Nightly`] has the running home make one every night, and say how that
//!   went.
//!
//! ```no_run
//! use cave_home_backup::{About, Backup, RecoveryKey, Restore, check};
//! use std::path::Path;
//!
//! # fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let about = About { program: "1.4.0".to_owned(), home: "Our home".to_owned() };
//! let backup = Backup::new("/var/lib/cave-home", about);
//! if let Some(key) = backup.choose(Path::new("/media/stick"))?.key {
//!     println!("write this down: {}", key.to_write_down());
//! }
//! let made = backup.make()?;
//!
//! // On the next computer, with the paper.
//! let key: RecoveryKey = "AGE-SECRET-KEY-1 …".parse()?;
//! let copy = made.folder.join(&made.name);
//! println!("{} files", check(&copy, &key, "1.4.0")?.files());
//! let restore = Restore {
//!     file: &copy,
//!     key: &key,
//!     data_dir: Path::new("/var/lib/cave-home"),
//!     replace: false,
//!     program: "1.4.0",
//! };
//! restore.run()?;
//! # Ok(())
//! # }
//! ```

mod backup;
mod contents;
mod copying;
mod error;
mod folder;
mod held;
mod keep;
mod key;
mod night;
mod nightly;
mod place;
mod reader;
mod reading;
mod restore;
mod settings;
mod steady;
mod stick;

pub use backup::{Backup, Choice, Chosen};
pub use contents::{About, Contents, Item};
pub use copying::{Copying, Part};
pub use error::{BackupError, Kind};
pub use keep::Keep;
pub use key::RecoveryKey;
pub use nightly::{Nightly, NightlySettings, PLATFORM, State};
pub use place::FOR_DISKS;
pub use reading::{check, look_at};
pub use restore::{Restore, Restored, may_restore};
pub use settings::{Made, Problem, Status};
pub use stick::{STICK, lines_for_a_stick};
