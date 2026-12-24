// SPDX-License-Identifier: Apache-2.0
//! Devices that need a person once: `cave-home hue pair <address>`, and
//! `cave-home vicare sign-in` for the heat pump.
//!
//! What comes of it is a file in the data folder. The home looks for it, also
//! while it runs ([`crate::adapters`]), and the file belongs to the user it runs
//! as.

use crate::adapters::{account, for_its_user, forget_the_account};
use crate::configuration::no_home_in;
use cave_home_hue::home::{Language, PairedBridge, PairingError};
use cave_home_hvac::home::{SignIn, SignInError};
use std::future::{Future, pending};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::pin::pin;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedReceiver;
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
        Some(ErrorKind::PermissionDenied) => for_its_user(folder),
        Some(ErrorKind::NotFound) => no_home_in(folder),
        // The log is in this language as well.
        _ => error.message(Language::English).to_owned(),
    }
}

/// How long somebody has to sign in in their browser.
const TIME_TO_SIGN_IN: Duration = Duration::from_secs(15 * 60);

/// Has somebody sign in with the maker of the heat pump, for the home with its data
/// in `folder`. `say` is given what they have to do, and `typed` has what they
/// write meanwhile, a line each.
///
/// # Errors
/// What is the matter, and what to do about it. Nobody is signed in then, or
/// whoever was before still is.
pub async fn sign_in_vicare(
    folder: &Path,
    mut say: impl FnMut(&str),
    mut typed: UnboundedReceiver<String>,
) -> Result<String, String> {
    let maker = account(folder)?;
    let sign_in = SignIn::begin(&maker, folder).map_err(|error| not_signed_in(&error, folder))?;
    let listener = where_it_comes_back(&maker.redirect).await;
    say(&format!(
        "Open this address in a browser, on this computer or on any other:\n\n{}\n\nSign in \
         there, and allow your home to ask about your heat pump. Then the browser goes to an \
         address that begins with {}\nIf it cannot show that page, that is all right: copy the \
         whole address out of the browser, paste it here and press Enter.",
        sign_in.address(),
        maker.redirect
    ));
    let mut comes_back = pin!(async {
        match &listener {
            Some(listener) => sign_in.listen(listener, TIME_TO_SIGN_IN).await,
            None => pending().await,
        }
    });
    let mut too_late = pin!(sleep(TIME_TO_SIGN_IN));
    let mut is_typing = true;
    let signed_in = loop {
        let line = tokio::select! {
            signed_in = &mut comes_back => break signed_in,
            () = &mut too_late => break Err(SignInError::Nobody),
            line = typed.recv(), if is_typing => line,
        };
        match line {
            Some(line) if line.trim().is_empty() => {}
            Some(line) => match sign_in.finish(&line).await {
                Err(error @ (SignInError::NotTheAnswer | SignInError::Away)) => {
                    say(&sentence(&error));
                }
                done => break done,
            },
            // Nobody can type anything here, and nobody comes back by themselves.
            None if listener.is_none() => break Err(SignInError::Nobody),
            None => is_typing = false,
        }
    };
    signed_in.map_err(|error| not_signed_in(&error, folder))?;
    let what_now = "You are signed in. If you have written `vicare:` since your home started, start \
                    it again with `sudo systemctl restart cave-home`. Otherwise your heat pump is \
                    in it within a minute.";
    Ok(what_now.to_owned())
}

/// Forgets the sign-in with the maker of the heat pump, for the home with its data
/// in `folder`.
///
/// # Errors
/// What is the matter, and what to do about it. Nothing has changed then.
pub fn sign_out_vicare(folder: &Path) -> Result<String, String> {
    forget_the_account(folder)?;
    let what_now = "Your home asks the maker of your heat pump nothing any more. If extra heat was \
                    on, set the hot water as you want it at the heat pump. On the maker's page \
                    for developers you can remove the client as well.";
    Ok(what_now.to_owned())
}

/// Listens at `redirect` for the browser that comes back, if that is an address of
/// this computer that nobody else uses.
async fn where_it_comes_back(redirect: &str) -> Option<TcpListener> {
    let place = redirect.strip_prefix("http://")?.split('/').next()?;
    let (host, port) = place.rsplit_once(':').unwrap_or((place, "80"));
    // The browser asks there first, or as soon as nobody answers at ::1.
    let host = if host == "localhost" {
        "127.0.0.1"
    } else {
        host
    };
    let listener = TcpListener::bind(format!("{host}:{port}")).await;
    listener.ok()
}

/// What a person reads who is not signed in.
fn not_signed_in(error: &SignInError, folder: &Path) -> String {
    match error {
        SignInError::NotSaved(reason) if reason.kind() == ErrorKind::PermissionDenied => {
            for_its_user(folder)
        }
        error => sentence(error),
    }
}

/// `error` as a sentence of its own.
fn sentence(error: &SignInError) -> String {
    let text = error.to_string();
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    format!("{}{}.", first.unwrap_or_default(), letters.as_str())
}

/// What somebody types at `input` from now on, a line each. It is read by a thread
/// of its own, which nobody waits for: a person may never press Enter.
#[must_use]
pub fn typed_at(input: io::Stdin) -> UnboundedReceiver<String> {
    let (sender, typed) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in input.lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    typed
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
