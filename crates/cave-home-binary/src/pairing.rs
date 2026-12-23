// SPDX-License-Identifier: Apache-2.0
//! Devices that need a person once: `cave-home hue pair <address>`.
//!
//! What comes of it is a file in the data folder. The home looks for it, also
//! while it runs ([`crate::adapters`]), and the file belongs to the user it runs
//! as.

use cave_home_hue::home::{Language, PairedBridge, PairingError};
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// How long somebody has to get to the bridge and press its button.
const PATIENCE: Duration = Duration::from_secs(90);

/// How often the bridge is asked meanwhile.
const AGAIN: Duration = Duration::from_secs(1);

/// Make the Hue bridge at `address` a part of the home with its data in `folder`.
/// `say` is given what the person at the bridge has to do meanwhile.
///
/// # Errors
/// What is the matter, and what to do about it. Nothing has changed then.
pub async fn pair_hue(
    folder: &Path,
    address: &str,
    mut say: impl FnMut(&str),
) -> Result<String, String> {
    let end = Instant::now() + PATIENCE;
    let mut is_asked = false;
    loop {
        let error = match PairedBridge::pair(folder, address).await {
            Ok(_) => {
                return Ok(
                    "Your Hue bridge belongs to your home now. If your home is running, its lamps \
                     are on the page within a minute."
                        .to_owned(),
                );
            }
            Err(error) => error,
        };
        match &error {
            PairingError::ButtonNotPressed if Instant::now() < end => {
                if !is_asked {
                    say("Press the big button on your Hue bridge now.");
                    is_asked = true;
                }
                sleep(AGAIN).await;
            }
            PairingError::NotSaved { reason } if reason.kind() == ErrorKind::PermissionDenied => {
                return Err(format!(
                    "The files in `{}` are for the user your home runs as: put `sudo` in front of \
                     this command.",
                    folder.display()
                ));
            }
            PairingError::NotSaved { reason } if reason.kind() == ErrorKind::NotFound => {
                return Err(format!(
                    "There is no home in `{}` yet. Start it once, or say where it is with \
                     `--data-dir`.",
                    folder.display()
                ));
            }
            // The log is in this language as well.
            error => return Err(error.message(Language::English).to_owned()),
        }
    }
}
