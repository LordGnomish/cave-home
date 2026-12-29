// SPDX-License-Identifier: Apache-2.0
//! What a page says about the form before.
//!
//! Nobody can go back to a page that is the answer to a form: the browser would
//! have to send the form once more, with the password in it if there is one,
//! and shows an error of its own instead. So a form that has led to nothing is
//! answered with the way back to the page it is from (`303 See Other`; RFC 9110,
//! section 15.4.4), and a cookie for that address tells the page what to say.
//!
//! The page takes the cookie away, so it says that once. The address says
//! nothing about it, and nothing that somebody has typed goes along.

use crate::cookies;
use cave_home_portal::page::{Entry, Problem};
use cave_home_portal::serving::HOME;
use hyper::HeaderMap;
use std::time::Duration;

/// The name of the cookie for the page at `page`. A browser sends the one for
/// the home to every other page as well, because the address of the home begins
/// all of them (RFC 6265, section 5.1.4). So that one has a name of its own.
const fn name(page: &str) -> &'static str {
    if page.len() == HOME.len() {
        "cave-home-message-at-home"
    } else {
        "cave-home-message"
    }
}

/// How long a browser keeps it when the page never comes. Whoever opens the
/// page later has not just tried.
const LASTS: Duration = Duration::from_secs(60);

/// Why somebody is on a page once more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    /// On the page for signing in: the password was wrong.
    Wrong,
    /// The same, and the next try has to wait.
    WrongAgain,
    /// Nobody has looked at it, because too many others were waiting.
    Later,
    /// It was not the form of a page that the browser has, or not all of it.
    Failed,
    /// Somebody has signed out, and the hub could not write that down.
    OutForNow,
    /// On the page about new devices: somebody has added one.
    Added,
    /// On any other page: the form has led to nothing, because of this.
    Refused(Problem),
}

impl Message {
    /// All there are.
    fn all() -> impl Iterator<Item = Self> {
        let of_signing_in = [
            Self::Wrong,
            Self::WrongAgain,
            Self::Later,
            Self::Failed,
            Self::OutForNow,
            Self::Added,
        ];
        let of_the_others = Problem::ALL.into_iter().map(Self::Refused);
        of_signing_in.into_iter().chain(of_the_others)
    }

    /// The value of the cookie.
    const fn value(self) -> &'static str {
        match self {
            Self::Wrong => "wrong",
            Self::WrongAgain => "again",
            Self::Later => "later",
            Self::Failed => "failed",
            Self::OutForNow => "out-for-now",
            Self::Added => "added",
            Self::Refused(problem) => match problem {
                Problem::NoPage => "no-page",
                Problem::OldPage => "old-page",
                Problem::NoDevice => "no-device",
                Problem::SilentDevice => "silent-device",
                Problem::NotAll => "not-all",
                Problem::NotPossible => "not-possible",
                Problem::NotDone => "not-done",
                Problem::NotPressed => "not-pressed",
                Problem::WrongCode => "wrong-code",
                Problem::TooManyCodes => "too-many-codes",
                Problem::TooManyCodesForTheAlarm => "too-many-codes-for-the-alarm",
                Problem::AskFirst => "ask-first",
                Problem::NoRoom => "no-room",
                Problem::RoomExists => "room-exists",
                Problem::RoomWithoutName => "room-without-name",
                Problem::Hub => "hub",
            },
        }
    }

    /// The one that a request for the page at `page` brings.
    pub fn of(headers: &HeaderMap, page: &str) -> Option<Self> {
        let is = |message: &Self, value| message.value().as_bytes() == value;
        cookies::values(headers, name(page))
            .find_map(|value| Self::all().find(|message| is(message, value)))
    }

    /// What the page for signing in shows then, with the `name` that everybody
    /// has. `None` if the message is for another page.
    pub const fn entry(self, name: &str) -> Option<Entry<'_>> {
        Some(match self {
            Self::Wrong => Entry::Wrong { name },
            Self::WrongAgain => Entry::WrongAgain { name },
            Self::Later => Entry::Later { name },
            Self::Failed => Entry::Failed { name },
            Self::OutForNow => Entry::OutForNow { name },
            Self::Added | Self::Refused(_) => return None,
        })
    }

    /// The header `Set-Cookie` for the way to the page at `page`.
    pub fn cookie(self, page: &str) -> String {
        with(self.value(), LASTS, page)
    }

    /// The header `Set-Cookie` for that page, which says it.
    pub fn no_cookie(page: &str) -> String {
        with("", Duration::ZERO, page)
    }
}

fn with(value: &str, lasts: Duration, page: &str) -> String {
    let (name, seconds) = (name(page), lasts.as_secs());
    format!("{name}={value}; Path={page}; HttpOnly; SameSite=Lax; Max-Age={seconds}")
}

#[cfg(test)]
mod tests {
    use super::Message;
    use crate::testing::TestResult;
    use cave_home_portal::serving::{HOME, SIGN_IN, SIGN_OUT};
    use hyper::HeaderMap;
    use hyper::header::{COOKIE, HeaderValue};
    use std::collections::BTreeSet;

    fn of_page(cookie: &str, page: &str) -> Result<Option<Message>, hyper::http::Error> {
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, HeaderValue::from_str(cookie)?);
        Ok(Message::of(&headers, page))
    }

    #[test]
    fn a_message_comes_back_and_nothing_else_is_one() -> TestResult {
        let of = |cookie: &str| of_page(cookie, SIGN_IN);
        for message in Message::all() {
            let cookie = message.cookie(SIGN_IN);
            let pair = cookie.split(';').next().unwrap_or_default();
            assert_eq!(of(pair)?, Some(message));
            assert_eq!(of(&format!("a=b; {pair}; c=d"))?, Some(message));
            // Another program on this computer has one with the same name.
            let two = format!("cave-home-message=dark; {pair}");
            assert_eq!(of(&two)?, Some(message));
            assert_eq!(of(&format!("{pair}er"))?, None);
        }
        let cookie = Message::no_cookie(SIGN_IN);
        assert_eq!(of(cookie.split(';').next().unwrap_or_default())?, None);
        assert_eq!(of("cave-home-session=wrong; wrong; later")?, None);
        assert_eq!(Message::of(&HeaderMap::new(), SIGN_IN), None);
        let values: BTreeSet<&str> = Message::all().map(Message::value).collect();
        assert_eq!(values.len(), Message::all().count(), "{values:?}");
        // The page for signing in has words for its own and for no other.
        for message in Message::all() {
            let is_for_another_page = matches!(message, Message::Added | Message::Refused(_));
            assert_eq!(message.entry("family").is_none(), is_for_another_page);
        }
        Ok(())
    }

    /// The browser sends both along to every other page.
    #[test]
    fn a_message_for_the_home_is_for_no_other_page() -> TestResult {
        let cookie = Message::Later.cookie(HOME);
        let pair = cookie.split(';').next().unwrap_or_default();
        assert_eq!(of_page(pair, HOME)?, Some(Message::Later));
        for other in [SIGN_IN, SIGN_OUT, "/room/a", "/device/light.a"] {
            assert_eq!(of_page(pair, other)?, None, "{other}");
            let of_the_other = Message::Wrong.cookie(other);
            let of_the_other = of_the_other.split(';').next().unwrap_or_default();
            let both = format!("{pair}; {of_the_other}");
            assert_eq!(of_page(&both, other)?, Some(Message::Wrong));
            assert_eq!(of_page(&both, HOME)?, Some(Message::Later));
        }
        Ok(())
    }
}
