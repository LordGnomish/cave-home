// SPDX-License-Identifier: Apache-2.0
//! What a running Portal says to the person at the hub (Charter §6.3). What is
//! wrong before it starts is in [`crate::error`], and what the file of the
//! sign-in says in [`crate::sign_in`].
//!
//! docs/ui-language.md has all of these sentences in three languages. The log
//! of the hub is in English so far.

use std::fmt::Display;
use std::path::Path;

/// The hub cannot take another connection at the moment.
pub const NO_ROOM: &str = "nobody else can open the page of your home at the moment; your home keeps \
                           trying, and if this does not pass, restart your hub";

/// The password was wrong, so many `times` since the last line about
/// `address`.
pub fn could_not_sign_in(address: impl Display, times: u32) -> String {
    let times = match times {
        0 | 1 => String::new(),
        times => format!(" ({times} times)"),
    };
    format!("somebody at {address} could not sign in to your home: the password was wrong{times}")
}

/// Somebody has pressed a button, and it did not do what it should, for this
/// `reason`.
pub fn button_did_not_work(reason: &str) -> String {
    format!("a button on the page of your home did not work: {reason}")
}

/// Nobody can say what the hub has found, for this `reason`.
pub fn cannot_say_what_is_new(reason: &str) -> String {
    format!("the page of your home cannot show what is new: {reason}")
}

/// What the file at `path` holds is no list of who is signed in.
pub fn list_is_damaged(path: &Path) -> String {
    format!(
        "the list of who is signed in to your home, `{}`, is damaged: everybody has to sign in \
         once more",
        path.display()
    )
}

/// The file at `path` is not up to date any more.
pub fn list_cannot_be_saved(path: &Path, reason: impl Display) -> String {
    format!(
        "the list of who is signed in to your home, `{}`, cannot be saved ({reason}): after the \
         next start everybody may have to sign in once more",
        path.display()
    )
}

/// The file at `path` still has somebody in it who wants to sign out.
pub fn list_cannot_be_changed(path: &Path, reason: impl Display) -> String {
    format!(
        "the list of who is signed in to your home, `{}`, can neither be saved nor removed \
         ({reason}): whoever signs out is signed in again after the next start — make its folder \
         writable for cave-home, or delete the file",
        path.display()
    )
}

/// A form came from a page that is at `origin`, and was sent to the home as
/// `host`.
pub fn has_two_names(origin: &str, host: &str) -> String {
    format!(
        "a sign-in or a button on the page {origin} did nothing, because it asked for your home as \
         {host}; if both are your home, the proxy in front of it has to pass on the name (`Host`) \
         as it is"
    )
}

/// Somebody has opened the page as `name`, and it was shown.
pub fn does_not_know(name: &str) -> String {
    format!(
        "somebody has opened the page of your home as {name}, a name your home does not know; if it \
         is yours, write it after `external_url` in configuration.yaml, and if not, somebody else \
         has it lead to your home"
    )
}

/// The same, and it was not shown.
pub fn was_not_shown(name: &str) -> String {
    format!(
        "the page of your home was not shown as {name}, because your home does not know this name; \
         if it is yours, write it after `external_url` in configuration.yaml"
    )
}

/// What `proxy` says about whom it asks for does not count.
pub fn unknown_proxy(proxy: impl Display) -> String {
    format!(
        "the proxy {proxy} says for whom it opens the page of your home, and your home does not go \
         by that; if the proxy is yours, write it after `trusted_proxies` in configuration.yaml"
    )
}

/// The page is there over HTTPS only, and `proxy` does not say how somebody came to it.
pub fn silent_proxy(proxy: impl Display) -> String {
    format!(
        "the proxy {proxy} does not say whether others can read along when somebody opens the page \
         of your home, so the page does not open there; have the proxy send `X-Forwarded-Proto`"
    )
}

/// Every browser has been signed out, because none has come for so many
/// `days`, by the date of the hub.
pub fn nobody_came_for(days: impl Display) -> String {
    format!(
        "nobody has opened the page of your home for {days} days, so everybody has to sign in once \
         more; if somebody has, check the date on your hub"
    )
}

/// The Portal has ended although nobody has stopped it.
pub fn page_is_gone(reason: impl Display) -> String {
    format!("the page of your home can no longer be opened ({reason}) — restart your hub")
}

#[cfg(test)]
mod tests {
    use super::{
        NO_ROOM, button_did_not_work, could_not_sign_in, does_not_know, has_two_names,
        list_cannot_be_changed, list_cannot_be_saved, list_is_damaged, nobody_came_for,
        page_is_gone, silent_proxy, unknown_proxy, was_not_shown,
    };
    use crate::error::PortalError;
    use crate::sign_in::People;
    use crate::testing::TestResult;
    use cave_home_sign_in::{Purpose, SignInError};
    use std::io;
    use std::path::{Path, PathBuf};

    /// The place for a value in the documentation.
    const VALUE: &str = "{}";

    /// Everything a person can read, in English.
    fn sentences() -> Vec<String> {
        let path = || PathBuf::from(VALUE);
        let reason = || io::Error::other(VALUE);
        let whose = People::WHOSE;
        let who_needs_it = People::WHO_NEEDS_IT;
        let of_the_sign_in = [
            SignInError::Folder {
                folder: path(),
                reason: reason(),
            },
            SignInError::Unreadable {
                whose,
                path: path(),
                reason: reason(),
            },
            SignInError::OpenToOthers {
                whose,
                path: path(),
            },
            SignInError::Damaged {
                whose,
                who_needs_it,
                path: path(),
            },
            SignInError::WrongLength {
                whose,
                who_needs_it,
                path: path(),
            },
            SignInError::NoRandomness {
                whose,
                reason: reason(),
            },
        ];
        let of_the_list = PortalError::Unreadable {
            path: path(),
            reason: reason(),
        };
        let while_running = [
            list_is_damaged(&path()),
            list_cannot_be_saved(&path(), VALUE),
            list_cannot_be_changed(&path(), VALUE),
            could_not_sign_in(VALUE, 1),
            could_not_sign_in(VALUE, 2).replace('2', VALUE),
            button_did_not_work(VALUE),
            NO_ROOM.to_owned(),
            has_two_names(VALUE, VALUE),
            does_not_know(VALUE),
            was_not_shown(VALUE),
            unknown_proxy(VALUE),
            silent_proxy(VALUE),
            nobody_came_for(VALUE),
            page_is_gone(VALUE),
        ];
        of_the_sign_in
            .map(|error| PortalError::from(error).to_string())
            .into_iter()
            .chain([of_the_list.to_string()])
            .chain(while_running)
            .collect()
    }

    /// They are about what a person knows (Charter §6.3), not about how the
    /// Portal works.
    #[test]
    fn they_are_in_the_words_of_the_home() {
        let not_theirs = [
            "accept",
            "address",
            "browser",
            "client",
            "connection",
            "cookie",
            "http",
            "server",
            "session",
            "socket",
        ];
        for sentence in sentences() {
            let sentence = sentence.to_lowercase();
            for word in not_theirs {
                assert!(!sentence.contains(word), "{word}: {sentence}");
            }
        }
    }

    /// docs/ui-language.md is the source: whoever changes a sentence there or
    /// here changes it in both.
    #[test]
    fn the_documentation_has_the_same_sentences_and_two_translations() -> TestResult {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ui-language.md");
        let documentation = std::fs::read_to_string(path)?;
        for english in sentences() {
            let row = documentation
                .lines()
                .find(|line| line.contains(&format!(" | {english} | ")))
                .ok_or_else(|| format!("docs/ui-language.md has no row with: {english}"))?;
            let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
            let [_, turkish, _, german] = cells[..] else {
                return Err(format!("not a row of four cells: {row}").into());
            };
            for translation in [turkish, german] {
                assert_ne!(translation, english);
                assert_eq!(
                    translation.matches(VALUE).count(),
                    english.matches(VALUE).count(),
                    "{translation}"
                );
            }
        }
        assert!(documentation.contains(People::REMARK));
        Ok(())
    }

    #[test]
    fn who_could_not_sign_in_is_said_in_plain_words() {
        let once = could_not_sign_in("192.0.0.7", 1);
        assert_eq!(
            once,
            "somebody at 192.0.0.7 could not sign in to your home: the password was wrong"
        );
        let thrice = could_not_sign_in("192.0.0.7", 3);
        assert_eq!(thrice, format!("{once} (3 times)"));
        for word in ["token", "session", "client", "credential", "login"] {
            assert!(!thrice.contains(word), "{thrice}");
        }
    }
}
