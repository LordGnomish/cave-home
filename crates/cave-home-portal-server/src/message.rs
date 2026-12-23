// SPDX-License-Identifier: Apache-2.0
//! What the page for signing in says about the try before.
//!
//! Nobody can go back to a page that is the answer to a form: the browser would
//! have to send the form once more, with the password in it, and shows an error
//! of its own instead. So a try that did not succeed is answered with the way
//! to the page for signing in (`303 See Other`; RFC 9110, section 15.4.4), and
//! a cookie tells that page what to say.
//!
//! The page takes the cookie away, so it says that once. The address says
//! nothing about it, and nothing that somebody has typed goes along.

use crate::cookies;
use crate::sign_in::People;
use cave_home_portal::page::Entry;
use cave_home_portal::serving::SIGN_IN;
use cave_home_sign_in::Purpose;
use hyper::HeaderMap;
use std::time::Duration;

/// The name of the cookie.
const NAME: &str = "cave-home-message";

/// How long a browser keeps it when the page never comes. Whoever opens the
/// page later has not just tried.
const LASTS: Duration = Duration::from_secs(60);

/// Why somebody is on the page for signing in once more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    /// The password was wrong.
    Wrong,
    /// The same, and the next try has to wait.
    WrongAgain,
    /// Nobody has looked at it, because too many others were waiting.
    Later,
    /// It was not the form of a page that the browser has, or not all of it.
    Failed,
}

impl Message {
    const ALL: [Self; 4] = [Self::Wrong, Self::WrongAgain, Self::Later, Self::Failed];

    /// The value of the cookie.
    const fn value(self) -> &'static str {
        match self {
            Self::Wrong => "wrong",
            Self::WrongAgain => "again",
            Self::Later => "later",
            Self::Failed => "failed",
        }
    }

    /// The one that a request brings.
    pub fn of(headers: &HeaderMap) -> Option<Self> {
        let is = |message: &Self, value| message.value().as_bytes() == value;
        cookies::values(headers, NAME)
            .find_map(|value| Self::ALL.into_iter().find(|message| is(message, value)))
    }

    /// What the page for signing in shows then, with the name that everybody
    /// has.
    pub const fn entry(self) -> Entry<'static> {
        let name = People::USER_NAME;
        match self {
            Self::Wrong => Entry::Wrong { name },
            Self::WrongAgain => Entry::WrongAgain { name },
            Self::Later => Entry::Later { name },
            Self::Failed => Entry::Failed { name },
        }
    }

    /// The header `Set-Cookie` for the way to the page.
    pub fn cookie(self) -> String {
        with(self.value(), LASTS)
    }

    /// The header `Set-Cookie` for the page that says it.
    pub fn no_cookie() -> String {
        with("", Duration::ZERO)
    }
}

fn with(value: &str, lasts: Duration) -> String {
    let seconds = lasts.as_secs();
    format!("{NAME}={value}; Path={SIGN_IN}; HttpOnly; SameSite=Lax; Max-Age={seconds}")
}

#[cfg(test)]
mod tests {
    use super::Message;
    use crate::testing::TestResult;
    use hyper::HeaderMap;
    use hyper::header::{COOKIE, HeaderValue};

    #[test]
    fn a_message_comes_back_and_nothing_else_is_one() -> TestResult {
        let of = |cookie: &str| -> Result<Option<Message>, hyper::http::Error> {
            let mut headers = HeaderMap::new();
            headers.insert(COOKIE, HeaderValue::from_str(cookie)?);
            Ok(Message::of(&headers))
        };
        for message in Message::ALL {
            let cookie = message.cookie();
            let pair = cookie.split(';').next().unwrap_or_default();
            assert_eq!(of(pair)?, Some(message));
            assert_eq!(of(&format!("a=b; {pair}; c=d"))?, Some(message));
            // Another program on this computer has one with the same name.
            let two = format!("cave-home-message=dark; {pair}");
            assert_eq!(of(&two)?, Some(message));
            assert_eq!(of(&format!("{pair}er"))?, None);
        }
        let cookie = Message::no_cookie();
        assert_eq!(of(cookie.split(';').next().unwrap_or_default())?, None);
        assert_eq!(of("cave-home-session=wrong; wrong; later")?, None);
        assert_eq!(Message::of(&HeaderMap::new()), None);
        Ok(())
    }
}
