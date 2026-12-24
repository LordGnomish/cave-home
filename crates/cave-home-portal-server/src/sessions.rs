// SPDX-License-Identifier: Apache-2.0
//! Who is signed in.
//!
//! Whoever signs in gets a [`Cookie`] with 256 random bits, and whoever sends
//! it is in. It is `HttpOnly`, so that a script does not see it, and
//! `SameSite=Lax`, so that a browser does not add it to a form of another
//! page. Over HTTPS it is `Secure` as well and has another name (`crate::door`),
//! and the id of its session is another one than on the plain page ([`Way`]).
//!
//! # What the hub keeps
//!
//! The hub keeps the [`Id`] of each session and when it was used last. The id
//! is a hash of the cookie and the password together. Nobody can make a cookie
//! from it, and nobody can find out the password with it: for either they
//! would have to know the 256 bits. With another password every cookie has
//! another id. So a new password ends all sessions, and nothing has to be kept
//! to notice that it is new.
//!
//! # The end of a session
//!
//! A session ends when somebody signs out, when it has not been used for
//! [`LONGEST_ABSENCE`], when there are [`SESSIONS`] others that were used more
//! recently, and when its browser signs in again. A page that is open uses it
//! all the time.
//!
//! While the hub runs it measures that with a clock that only goes forward.
//! For a session that was not used since the start it needs the calendar, and
//! the date may be wrong: a hub without a battery for its clock starts in 1970
//! and has the right date when it has asked in the network. So the file keeps
//! the date of such a session until it is used again, a date that has not come
//! yet counts as today, and by the calendar alone nobody is signed out for
//! good before the hub has run for a while ([`Sessions::end_unused`]).

use crate::limits::{LONGEST_ABSENCE, LONGEST_COOKIE, SESSIONS};
use crate::{cookies, hex};
use cave_home_sign_in::random;
use hyper::HeaderMap;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::sync::Notify;
use tokio::time::Instant;

/// The name of the cookie. A browser sends the cookies of all programs on one
/// computer to each of them, so it says whose it is.
pub const NAME: &str = "cave-home-session";

/// Its name over HTTPS. A browser takes a cookie with such a name from an encrypted
/// page only, for all of the host (draft-ietf-httpbis-rfc6265bis, section 4.1.3).
const ENCRYPTED_NAME: &str = "__Host-cave-home-session";

/// How a request has come. A session belongs to the way on which it began: what was
/// sent over a plain connection can be known to others, and is nobody over HTTPS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Way {
    #[default]
    Plain,
    Encrypted,
}

/// How often a browser is given its cookie anew, so that it keeps it.
const RENEWAL: Duration = Duration::from_secs(24 * 60 * 60);

/// What a browser is told by. It is a secret and has no `Debug`.
///
/// Everybody who opens the page for signing in gets one, which says nothing
/// but that a form comes from the browser the page was sent to. To sign in
/// means to get another one that is a session.
#[derive(Clone)]
pub struct Cookie([u8; 32], Way);

impl Cookie {
    /// A new one that nobody has.
    ///
    /// # Errors
    /// The operating system gave no random numbers.
    pub fn new() -> io::Result<Self> {
        random().map(|digits| Self(digits, Way::Plain))
    }

    /// The same one for a session that begins on this `way`.
    pub const fn on(self, way: Way) -> Self {
        Self(self.0, way)
    }

    pub const fn way(&self) -> Way {
        self.1
    }

    /// Those of a request.
    pub fn of(headers: &HeaderMap) -> Vec<Self> {
        let names = [(NAME, Way::Plain), (ENCRYPTED_NAME, Way::Encrypted)];
        let found = names.into_iter().flat_map(|(name, way)| {
            let digits = cookies::values(headers, name).filter_map(hex::decode);
            digits.map(move |digits| Self(digits, way))
        });
        found.collect()
    }

    /// The header `Set-Cookie` for somebody who has not signed in: the browser
    /// keeps it until it is closed.
    pub fn for_a_visitor(&self) -> String {
        let value = hex::encode(&self.0);
        format!("{NAME}={value}; Path=/; HttpOnly; SameSite=Lax")
    }

    /// The header `Set-Cookie` for somebody who has signed in.
    pub fn for_somebody_signed_in(&self) -> String {
        let seconds = LONGEST_COOKIE.as_secs();
        format!("{}; Max-Age={seconds}", self.for_a_visitor())
    }

    /// The header `Set-Cookie` for somebody who has signed out: the browser
    /// drops the cookie.
    pub fn for_nobody() -> String {
        format!("{NAME}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
    }

    /// What the forms on the pages for this browser send back. It is a hash of
    /// the cookie, so nobody comes from a page to the cookie, and nobody
    /// without the cookie to this.
    pub fn form_token(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(b"cave-home form\0");
        hash.update(self.0);
        hex::encode(&hash.finalize())
    }

    /// Whether `token` is the one of a form for this browser. How long that
    /// takes says nothing about where they differ.
    pub fn is_token(&self, token: &str) -> bool {
        let expected = self.form_token();
        expected.as_bytes().ct_eq(token.as_bytes()).into()
    }
}

/// Those that the browser of an encrypted request has for the plain page. They open
/// nothing there.
#[derive(Clone, Default)]
pub struct PlainCookies(Arc<[Cookie]>);

impl From<Vec<Cookie>> for PlainCookies {
    fn from(cookies: Vec<Cookie>) -> Self {
        Self(cookies.into())
    }
}

impl PlainCookies {
    pub fn get(&self) -> Vec<Cookie> {
        self.0.to_vec()
    }
}

/// What the hub knows a session by. It is no secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(pub [u8; 32]);

/// Somebody who is signed in.
pub struct SignedIn {
    pub id: Id,
    pub cookie: Cookie,
}

struct Session {
    used: Used,
    /// When the browser was given its cookie last.
    renewed: Option<Instant>,
}

/// When a session was used last. In the order of the variants: any time before
/// the start is longer ago than every time since.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Used {
    /// Before this hub was started, in seconds since 1970, as the file says.
    Before(u64),
    /// Since then.
    At(Instant),
}

impl Used {
    /// Whether that is too long ago.
    fn is_over(self, now: Instant, today: u64) -> bool {
        let absence = match self {
            Self::Before(date) => Duration::from_secs(today.saturating_sub(date)),
            Self::At(time) => now.saturating_duration_since(time),
        };
        absence > LONGEST_ABSENCE
    }

    /// What the file has to say about it.
    fn date(self, now: Instant, today: u64) -> u64 {
        match self {
            Self::Before(date) => date,
            Self::At(time) => {
                let absence = now.saturating_duration_since(time);
                today.saturating_sub(absence.as_secs())
            }
        }
    }
}

/// The sessions of a home.
pub struct Sessions {
    /// A hash that has taken what every id begins with.
    beginning: Sha256,
    open: Mutex<HashMap<Id, Session>>,
    changed: Notify,
}

impl Sessions {
    /// The sessions that were begun with `password` and are in `kept`: for
    /// each when it was used last, in seconds since 1970.
    pub fn new(password: &str, kept: &BTreeMap<Id, u64>) -> Self {
        let mut beginning = Sha256::new();
        for part in ["cave-home session", password] {
            beginning.update(part);
            beginning.update([0]);
        }
        let open = kept.iter().map(|(id, date)| {
            let session = Session {
                used: Used::Before(*date),
                renewed: None,
            };
            (*id, session)
        });
        Self {
            beginning,
            open: Mutex::new(open.collect()),
            changed: Notify::new(),
        }
    }

    fn id(&self, cookie: &Cookie) -> Id {
        let mut hash = self.beginning.clone();
        hash.update(cookie.0);
        if cookie.1 == Way::Encrypted {
            hash.update(b"\0encrypted");
        }
        Id(hash.finalize().into())
    }

    /// Who comes with these cookies on this date, `None` if nobody is signed in
    /// with one of them. The session is used by that.
    pub fn find(&self, cookies: Vec<Cookie>, today: SystemTime) -> Option<SignedIn> {
        cookies.into_iter().find_map(|cookie| {
            let id = self.id(&cookie);
            self.touch(id, today).then_some(SignedIn { id, cookie })
        })
    }

    /// Use the session `id`. Returns whether there is one that is not over. One
    /// that is over stays where it is: with another date it may not be.
    pub fn touch(&self, id: Id, today: SystemTime) -> bool {
        let (now, today) = (Instant::now(), seconds(today));
        self.open.lock().get_mut(&id).is_some_and(|session| {
            let is_open = !session.used.is_over(now, today);
            if is_open {
                session.used = Used::At(now);
            }
            is_open
        })
    }

    /// Begin a session for the browser that gets `cookie`. Those with an id in
    /// `in_use` have a page open. Returns the ids of the sessions that had to
    /// end for it.
    pub fn begin(&self, cookie: &Cookie, in_use: &[Id]) -> Vec<Id> {
        let now = Instant::now();
        let mut open = self.open.lock();
        for id in in_use {
            if let Some(session) = open.get_mut(id) {
                session.used = Used::At(now);
            }
        }
        let mut ended = Vec::new();
        while open.len() >= SESSIONS {
            let least_recent = open.iter().min_by_key(|(_, session)| session.used);
            let Some(id) = least_recent.map(|(id, _)| *id) else {
                break;
            };
            open.remove(&id);
            ended.push(id);
        }
        let session = Session {
            used: Used::At(now),
            renewed: Some(now),
        };
        open.insert(self.id(cookie), session);
        drop(open);
        self.changed.notify_one();
        ended
    }

    /// End the session `id`.
    pub fn end(&self, id: Id) {
        self.open.lock().remove(&id);
        self.changed.notify_one();
    }

    /// Whether the browser of the session `id` is to be given its cookie once
    /// more, which it is then.
    pub fn renew(&self, id: Id) -> bool {
        let now = Instant::now();
        self.open.lock().get_mut(&id).is_some_and(|session| {
            let is_due = session
                .renewed
                .is_none_or(|renewed| now.saturating_duration_since(renewed) >= RENEWAL);
            if is_due {
                session.renewed = Some(now);
            }
            is_due
        })
    }

    /// End the sessions that are over by now. Those in `in_use` have a page
    /// open. Returns whether that was everybody.
    ///
    /// It is not to be asked for right after the start, when the date may be a
    /// wrong one.
    pub fn end_unused(&self, in_use: &[Id], today: SystemTime) -> bool {
        let (now, today) = (Instant::now(), seconds(today));
        let mut open = self.open.lock();
        let was_anybody_in = !open.is_empty();
        open.retain(|id, session| {
            if in_use.contains(id) {
                session.used = Used::At(now);
            }
            !session.used.is_over(now, today)
        });
        was_anybody_in && open.is_empty()
    }

    /// What is to be kept, as [`new`](Self::new) takes it. Those in `in_use`
    /// have a page open.
    pub fn to_keep(&self, in_use: &[Id], today: SystemTime) -> BTreeMap<Id, u64> {
        let (now, today) = (Instant::now(), seconds(today));
        let mut open = self.open.lock();
        let kept = open.iter_mut().map(|(id, session)| {
            if in_use.contains(id) {
                session.used = Used::At(now);
            }
            (*id, session.used.date(now, today))
        });
        let kept = kept.collect();
        drop(open);
        kept
    }

    /// Wait until a session has begun or ended.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }
}

/// `time` in seconds since 1970.
fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    //! The clock is paused and moves when a test says so.

    use super::{Cookie, Id, RENEWAL, Sessions, Way, seconds};
    use crate::limits::{LONGEST_ABSENCE, SESSIONS};
    use crate::testing::{TestError, TestResult};
    use hyper::HeaderMap;
    use hyper::header::{COOKIE, HeaderValue};
    use std::collections::BTreeMap;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::time::{advance, timeout};

    const PASSWORD: &str = "acde-fhjk-mnpr";
    const MOMENT: Duration = Duration::from_millis(1);
    const SECOND: Duration = Duration::from_secs(1);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn none() -> Sessions {
        Sessions::new(PASSWORD, &BTreeMap::new())
    }

    fn is_in(sessions: &Sessions, cookie: &Cookie) -> bool {
        is_in_on(SystemTime::now(), sessions, cookie)
    }

    /// Whether `cookie` lets a browser in on this `date`.
    fn is_in_on(date: SystemTime, sessions: &Sessions, cookie: &Cookie) -> bool {
        sessions.find(vec![cookie.clone()], date).is_some()
    }

    fn begun(sessions: &Sessions) -> std::io::Result<Cookie> {
        let cookie = Cookie::new()?;
        sessions.begin(&cookie, &[]);
        Ok(cookie)
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_ends_after_ninety_days_without_use() -> TestResult {
        let sessions = none();
        let cookie = begun(&sessions)?;
        // It lasts as long as it is used.
        for _ in 0..10 {
            advance(LONGEST_ABSENCE).await;
            assert!(is_in(&sessions, &cookie));
        }
        advance(LONGEST_ABSENCE + MOMENT).await;
        assert!(!is_in(&sessions, &cookie));
        assert!(sessions.end_unused(&[], SystemTime::now()));
        assert!(sessions.to_keep(&[], SystemTime::now()).is_empty());
        // So does one that nobody comes with any more.
        begun(&sessions)?;
        advance(LONGEST_ABSENCE).await;
        assert!(!sessions.end_unused(&[], SystemTime::now()));
        assert_eq!(sessions.to_keep(&[], SystemTime::now()).len(), 1);
        advance(MOMENT).await;
        assert!(sessions.end_unused(&[], SystemTime::now()));
        assert!(sessions.to_keep(&[], SystemTime::now()).is_empty());
        assert!(!sessions.end_unused(&[], SystemTime::now()), "nobody is in");
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn when_some_sessions_end_the_others_stay() -> TestResult {
        let sessions = none();
        let (page, unused) = (begun(&sessions)?, begun(&sessions)?);
        advance(LONGEST_ABSENCE).await;
        let recent = begun(&sessions)?;
        advance(MOMENT).await;
        let today = SystemTime::now();
        assert!(!sessions.end_unused(&[sessions.id(&page)], today));
        let kept: Vec<Id> = sessions.to_keep(&[], today).into_keys().collect();
        assert_eq!(kept.len(), 2);
        assert!(!kept.contains(&sessions.id(&unused)));
        assert!(is_in(&sessions, &page) && is_in(&sessions, &recent));
        Ok(())
    }

    /// The file is written when it is news who is signed in.
    #[tokio::test(start_paused = true)]
    async fn it_is_news_when_a_session_begins_or_ends() -> TestResult {
        let sessions = none();
        let is_news = async || timeout(SECOND, sessions.changed()).await.is_ok();
        assert!(!is_news().await);
        let cookie = begun(&sessions)?;
        assert!(is_news().await);
        assert!(is_in(&sessions, &cookie));
        assert!(!is_news().await, "it is only used");
        sessions.end(sessions.id(&cookie));
        assert!(is_news().await);

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn an_open_page_uses_its_session() -> TestResult {
        let sessions = none();
        let cookie = begun(&sessions)?;
        let id = sessions.id(&cookie);
        for _ in 0..200 {
            advance(DAY).await;
            sessions.to_keep(&[id], SystemTime::now());
        }
        assert!(is_in(&sessions, &cookie));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn for_one_more_the_one_ends_that_was_used_least_recently() -> TestResult {
        let sessions = none();
        let mut cookies = Vec::new();
        for _ in 0..SESSIONS {
            let cookie = Cookie::new()?;
            assert_eq!(sessions.begin(&cookie, &[]), []);
            cookies.push(cookie);
            advance(SECOND).await;
        }
        // The first one was used since, and the second has a page open.
        assert!(is_in(&sessions, &cookies[0]));
        advance(SECOND).await;
        let in_use = [sessions.id(&cookies[1])];
        let ended = sessions.begin(&Cookie::new()?, &in_use);
        assert_eq!(ended, [sessions.id(&cookies[2])]);
        for (number, cookie) in cookies.iter().enumerate() {
            assert_eq!(is_in(&sessions, cookie), number != 2, "{number}");
        }
        assert_eq!(sessions.to_keep(&[], SystemTime::now()).len(), SESSIONS);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_browser_gets_its_cookie_again_once_a_day() -> TestResult {
        let sessions = none();
        let cookie = begun(&sessions)?;
        let id = sessions.id(&cookie);
        assert!(!sessions.renew(id), "it has just got it");
        advance(RENEWAL.saturating_sub(SECOND)).await;
        assert!(!sessions.renew(id));
        advance(SECOND).await;
        assert!(sessions.renew(id));
        assert!(!sessions.renew(id));

        // After a start the hub does not know when that was.
        let today = SystemTime::now();
        let after = Sessions::new(PASSWORD, &sessions.to_keep(&[], today));
        assert!(after.renew(id));
        assert!(!after.renew(id));
        sessions.end(id);
        assert!(!sessions.renew(id));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn the_time_without_use_goes_on_while_the_hub_is_off() -> TestResult {
        let monday = UNIX_EPOCH + 20_000 * DAY;
        let sessions = none();
        let cookie = begun(&sessions)?;
        advance(30 * DAY).await;
        let kept = sessions.to_keep(&[], monday);
        let used: Vec<u64> = kept.values().copied().collect();
        assert_eq!(used, [19_970 * DAY.as_secs()]);

        let is_in_after = |days: u32| {
            let after = Sessions::new(PASSWORD, &kept);
            is_in_on(monday + days * DAY, &after, &cookie)
        };
        assert!(is_in_after(60), "on the ninetieth day");
        assert!(!is_in_after(61));
        // The clock of the hub is not right yet: it says 1970.
        assert!(is_in_on(
            UNIX_EPOCH,
            &Sessions::new(PASSWORD, &kept),
            &cookie
        ));
        Ok(())
    }

    /// The sessions of a hub that has been started with `kept` in its file.
    fn started(kept: &BTreeMap<Id, u64>) -> Sessions {
        Sessions::new(PASSWORD, kept)
    }

    /// Day 20,000 is in October of 2024.
    fn day(number: u32) -> SystemTime {
        UNIX_EPOCH + number * DAY
    }

    /// A session that was used last on day 20,000, and what the file has of it.
    fn kept_since_then() -> Result<(Cookie, BTreeMap<Id, u64>), TestError> {
        let sessions = none();
        let cookie = begun(&sessions)?;
        Ok((cookie, sessions.to_keep(&[], day(20_000))))
    }

    /// A hub without a battery for its clock starts in 1970 and is told the
    /// right date a moment later. If it loses its power before the next save,
    /// the file has what it had.
    #[tokio::test(start_paused = true)]
    async fn a_wrong_date_at_the_start_does_not_get_into_the_file() -> TestResult {
        let (cookie, kept) = kept_since_then()?;
        let sessions = started(&kept);
        assert_eq!(sessions.to_keep(&[], UNIX_EPOCH), kept);
        assert_eq!(sessions.to_keep(&[], day(20_010)), kept);
        // Its use is what changes the date.
        assert!(is_in_on(day(20_010), &sessions, &cookie));
        let used: Vec<u64> = sessions.to_keep(&[], day(20_010)).into_values().collect();
        assert_eq!(used, [20_010 * DAY.as_secs()]);
        Ok(())
    }

    /// The dates in the file may be anything, also some that are to come.
    #[tokio::test(start_paused = true)]
    async fn whoever_came_since_the_start_was_there_more_recently_than_the_others() -> TestResult {
        let before = none();
        let mut cookies = Vec::new();
        let mut kept = BTreeMap::new();
        for number in 0..SESSIONS {
            let cookie = begun(&before)?;
            kept.insert(before.id(&cookie), seconds(day(100)) + number as u64);
            cookies.push(cookie);
        }
        let sessions = started(&kept);
        assert!(is_in_on(day(1), &sessions, &cookies[0]));
        let ended = sessions.begin(&Cookie::new()?, &[]);
        assert_eq!(ended, [before.id(&cookies[1])]);
        Ok(())
    }

    /// To start is not to use.
    #[tokio::test(start_paused = true)]
    async fn a_session_that_nobody_uses_ends_however_often_the_hub_starts() -> TestResult {
        let (cookie, mut kept) = kept_since_then()?;
        for today in [20_030, 20_060, 20_090] {
            let sessions = started(&kept);
            sessions.to_keep(&[], UNIX_EPOCH);
            kept = sessions.to_keep(&[], day(today));
        }
        assert!(is_in_on(day(20_090), &started(&kept), &cookie));
        assert!(!is_in_on(day(20_091), &started(&kept), &cookie));
        Ok(())
    }

    /// Nobody is signed out for good by a date that is months ahead and is put
    /// right in the first hour.
    #[tokio::test(start_paused = true)]
    async fn a_date_that_is_too_late_at_the_start_ends_no_session() -> TestResult {
        let (cookie, kept) = kept_since_then()?;
        let sessions = started(&kept);
        assert_eq!(sessions.to_keep(&[], day(20_100)), kept);
        assert!(!is_in_on(day(20_100), &sessions, &cookie));
        assert!(is_in_on(day(20_010), &sessions, &cookie));
        // It does when the hub has run for a while with that date.
        let sessions = started(&kept);
        assert!(sessions.end_unused(&[], day(20_100)));
        assert!(!is_in_on(day(20_010), &sessions, &cookie));
        Ok(())
    }

    #[tokio::test]
    async fn a_session_belongs_to_the_password_it_was_begun_with() -> TestResult {
        let sessions = none();
        let cookie = begun(&sessions)?;
        let today = SystemTime::now();
        let kept = sessions.to_keep(&[], today);
        assert!(is_in(&Sessions::new(PASSWORD, &kept), &cookie));
        for other in ["acde-fhjk-mnpt", "", "acde-fhjk-mnpr\0"] {
            assert!(!is_in(&Sessions::new(other, &kept), &cookie));
        }
        Ok(())
    }

    /// The three things that are made from the same 256 bits have nothing in
    /// common.
    #[tokio::test]
    async fn a_token_and_an_id_say_nothing_about_the_cookie() -> TestResult {
        let sessions = none();
        let cookie = begun(&sessions)?;
        let Id(id) = sessions.id(&cookie);
        let id = crate::hex::encode(&id);
        let secret = crate::hex::encode(&cookie.0);
        let token = cookie.form_token();
        assert!(cookie.is_token(&token));
        for other in [&id, &secret, &Cookie::new()?.form_token(), ""] {
            assert!(!cookie.is_token(other));
        }
        assert_ne!(id, secret);
        // Neither the token nor the id of a session is a cookie for it.
        for text in [token, id] {
            let digits = crate::hex::decode(text.as_bytes()).ok_or("no digits")?;
            assert!(!is_in(&sessions, &Cookie(digits, Way::Plain)));
        }
        Ok(())
    }

    /// The cookies of other programs may have any bytes in them.
    #[test]
    fn a_cookie_is_found_among_others() -> TestResult {
        let cookie = Cookie::new()?;
        let mine = cookie.for_a_visitor();
        let mine = mine.split(';').next().ok_or("no value")?;
        let mut value = b"name=J\xfcrgen; ".to_vec();
        value.extend_from_slice(mine.as_bytes());
        value.extend_from_slice("; ad=ğ".as_bytes());
        let mut headers = HeaderMap::new();
        headers.append(COOKIE, HeaderValue::from_static("a=b"));
        headers.append(COOKIE, HeaderValue::from_bytes(&value)?);
        let found = Cookie::of(&headers);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, cookie.0);
        Ok(())
    }
}
