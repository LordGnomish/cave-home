// SPDX-License-Identifier: Apache-2.0
//! Devices that need a person once: `cave-home hue pair <address>`.
//!
//! What comes of it is a file in the data folder. The home looks for it, also
//! while it runs ([`crate::adapters`]), and the file belongs to the user it runs
//! as.

use crate::configuration::no_home_in;
use cave_home_hue::home::{Language, PairedBridge, PairingError};
use std::future::Future;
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
    let paired = until_pressed(|| PairedBridge::pair(folder, address), &mut say).await;
    paired.map_err(|error| told(&error, folder))?;
    let what_now = "Your Hue bridge belongs to your home now. If your home is running, its lamps \
                    are on the page within a minute.";
    Ok(what_now.to_owned())
}

/// Has `pair` ask the bridge until somebody has pressed its button, but not longer
/// than [`PATIENCE`]. `say` is given what they have to do.
async fn until_pressed<T, F>(
    pair: impl Fn() -> F,
    say: &mut impl FnMut(&str),
) -> Result<T, PairingError>
where
    F: Future<Output = Result<T, PairingError>>,
{
    let end = Instant::now() + PATIENCE;
    let mut is_asked = false;
    loop {
        match pair().await {
            Err(PairingError::ButtonNotPressed) if Instant::now() < end => {}
            done => return done,
        }
        if !is_asked {
            say("Press the big button on your Hue bridge now.");
            is_asked = true;
        }
        sleep(AGAIN).await;
    }
}

/// What a person reads whose bridge is no part of the home in `folder`.
fn told(error: &PairingError, folder: &Path) -> String {
    let reason = match error {
        PairingError::NotSaved { reason } => Some(reason.kind()),
        _ => None,
    };
    match reason {
        Some(ErrorKind::PermissionDenied) => format!(
            "The files in `{}` are for the user your home runs as: put `sudo` in front of this \
             command.",
            folder.display()
        ),
        Some(ErrorKind::NotFound) => no_home_in(folder),
        // The log is in this language as well.
        _ => error.message(Language::English).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the bridge belongs to the home if somebody presses the button after
    /// so many seconds, how long that takes, and what they are told meanwhile.
    async fn pressed_after(seconds: u64) -> (bool, u64, Vec<String>) {
        let begin = Instant::now();
        let ask = || async move {
            let is_pressed = begin.elapsed().as_secs() >= seconds;
            is_pressed
                .then_some(())
                .ok_or(PairingError::ButtonNotPressed)
        };
        let mut said = Vec::new();
        let paired = until_pressed(ask, &mut |words: &str| said.push(words.to_owned())).await;
        (paired.is_ok(), begin.elapsed().as_secs(), said)
    }

    #[tokio::test(start_paused = true)]
    async fn somebody_has_a_while_to_get_to_the_bridge() {
        let press = "Press the big button on your Hue bridge now.".to_owned();
        assert_eq!(pressed_after(0).await, (true, 0, Vec::new()));
        assert_eq!(pressed_after(40).await, (true, 40, vec![press.clone()]));
        assert_eq!(pressed_after(600).await, (false, 90, vec![press]));
    }

    #[test]
    fn whoever_cannot_leave_anything_there_is_told_what_to_do() {
        let folder = Path::new("/var/lib/cave-home");
        for (kind, expected) in [
            (ErrorKind::PermissionDenied, "put `sudo` in front"),
            (
                ErrorKind::NotFound,
                "There is no home in `/var/lib/cave-home` yet",
            ),
            (ErrorKind::StorageFull, "free space"),
        ] {
            let reason = kind.into();
            let told = told(&PairingError::NotSaved { reason }, folder);
            assert!(told.contains(expected), "{told}");
        }
        let told = told(&PairingError::NotABridge, folder);
        assert!(told.contains("another device"), "{told}");
    }
}
