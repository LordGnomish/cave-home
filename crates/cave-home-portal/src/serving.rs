// SPDX-License-Identifier: Apache-2.0
//! What the server that sends the pages has to know: addresses, the fields of
//! the forms, headers and files.
//!
//! | request | answer |
//! |---|---|
//! | `GET` [`HOME`] | [`Pages::home`], with [`PAGE_HEADERS`] |
//! | `POST` [`ACTION`] with [`field::ENTITY`], [`field::ACTION`], [`field::TOKEN`], and [`field::SURE`] after a question | `303 See Other` to [`HOME`] as soon as the device has been told, or what is below for a form that leads to nothing |
//! | `GET` [`Address::Device`] | [`Pages::device`], with [`PAGE_HEADERS`] |
//! | `POST` [`Address::Device`] with the fields of [`ACTION`], and [`field::VALUE`] or [`field::CODE`] for what needs one | `303 See Other` to the same address, or as for [`ACTION`] |
//! | `POST` [`Address::Device`] with [`RENAME`] as its [`field::ACTION`], [`field::NAME`], [`field::ROOM`], [`field::NEW_ROOM`], [`field::OTHERS`], [`field::TOKEN`] | the same |
//! | `GET` [`Address::Room`] | [`Pages::room`], with [`PAGE_HEADERS`] |
//! | `POST` [`Address::Room`] with the fields of [`ACTION`] | `303 See Other` to the same address, or as for [`ACTION`] |
//! | `POST` [`ACTION`] or [`Address::Room`] with a word of [`Together`] as its [`field::ACTION`], [`field::TOKEN`], and [`field::NAMED`] for everything closed | the same, for everything in the home or in the room |
//! | `POST` [`Address::Room`] with [`RENAME`] as its [`field::ACTION`], [`field::NAME`], [`field::TOKEN`] | the same |
//! | `POST` [`Address::Room`] with [`REMOVE_ROOM`] as its [`field::ACTION`], and [`field::TOKEN`] | `303 See Other` to [`HOME`], or as for [`ACTION`] |
//! | `GET` [`Time::path`] | [`Pages::energy`], with [`PAGE_HEADERS`] |
//! | `GET` [`NEW_DEVICES`] | [`Pages::new_devices`], with [`PAGE_HEADERS`] |
//! | `POST` [`NEW_DEVICES`] with [`ADD`] as its [`field::ACTION`], [`field::ENTITY`], [`field::TOKEN`] | `303 See Other` to the same address, which says once what has come of it |
//! | `GET` [`DAYS`] | [`Pages::days`], with [`PAGE_HEADERS`] |
//! | `GET` [`list_at`] | [`Pages::list_page`], with [`PAGE_HEADERS`] |
//! | `POST` [`list_at`] with a word of [`ListWish`] as its [`field::ACTION`], [`field::TOKEN`], and [`field::NAME`] for one more or [`field::ENTRY`] for one that is there | `303 See Other` to the same address, or as for [`ACTION`] |
//! | `GET` [`SIGN_OUT`] | [`Pages::sign_out`], with [`PAGE_HEADERS`] |
//! | `POST` [`SIGN_OUT`] with a word of [`SignOut`] as its [`field::ACTION`], and [`field::TOKEN`] | `303 See Other` to [`SIGN_IN`], or as for [`ACTION`] |
//! | `GET` [`EVENTS`] | the events of [`crate::live`] for the home, with [`EVENT_HEADERS`] |
//! | `GET` [`Address::events`] | the events for that page |
//! | `GET` [`SIGN_IN`] | [`Pages::sign_in`], with [`PAGE_HEADERS`] |
//! | `POST` [`SIGN_IN`] with [`field::NAME`], [`field::PASSWORD`], [`field::TOKEN`] | `303 See Other` to [`HOME`], or back to [`SIGN_IN`], where [`Pages::sign_in`] says once what was wrong |
//! | `GET` of an address [`file()`] knows | the file, with [`File::headers`]; without a sign-in, the page for signing in needs them too |
//!
//! Somebody who has to sign in first is sent to [`SIGN_IN`] with `303 See
//! Other`, from [`HOME`], [`DAYS`], [`list_at`], [`ACTION`], [`EVENTS`] and every
//! [`Address`] alike: the script of the page follows and opens the sign-in.
//!
//! No page is the answer to a form that a browser sends by itself: nobody could
//! go back to it later, because the browser would have to send the form once
//! more. When it leads to nothing the answer is `303 See Other` to the page the
//! form is from, at [`Problem::place`] if there is one, and that page says once
//! why ([`Pages::refused`]). There is one exception. A browser that keeps no
//! cookies cannot be told on the next page why it is not signed in, so it gets
//! that page as the answer, with `403 Forbidden`.
//!
//! The script of a page is told at once, with [`Pages::problem`] and
//! [`Problem::status`]. A browser that shows the answer to a form itself asks
//! for `text/html`, and the script for anything (`Accept`).
//!
//! [`Together`]: crate::together::Together
//! [`Pages::device`]: crate::page::Pages::device
//! [`Pages::room`]: crate::page::Pages::room
//! [`Pages::new_devices`]: crate::page::Pages::new_devices
//! [`Pages::days`]: crate::page::Pages::days
//! [`Pages::list_page`]: crate::page::Pages::list_page
//! [`Pages::sign_out`]: crate::page::Pages::sign_out
//! [`Time::path`]: crate::page::Time::path
//! [`Pages::energy`]: crate::page::Pages::energy
//! [`Pages::home`]: crate::page::Pages::home
//! [`Pages::sign_in`]: crate::page::Pages::sign_in
//! [`Pages::problem`]: crate::page::Pages::problem
//! [`Pages::refused`]: crate::page::Pages::refused
//! [`Problem::place`]: crate::page::Problem::place
//! [`Problem::status`]: crate::page::Problem::status

use crate::palette::{Colour, Palette, WHITES, sources};
use crate::theme::{Mode, Theme};
use std::borrow::Cow;
use std::fmt::Write;

/// The page of the home.
pub const HOME: &str = "/";

/// Where the buttons of the tiles go.
pub const ACTION: &str = "/action";

/// The changes while a page is open.
pub const EVENTS: &str = "/events";

/// The page for signing in, and where its form goes.
pub const SIGN_IN: &str = "/sign-in";

/// The file on the hub that has the password of the family.
pub const SIGN_IN_FILE: &str = "portal-sign-in.txt";

/// The page about the encrypted connection ([`crate::trust`]). Anybody can open it.
pub const TRUST: &str = "/certificate";

/// The file that is loaded there: the certificate of the authority of the home, with
/// the type [`TRUST_FILE_TYPE`].
pub const TRUST_FILE: &str = "/certificate/cave-home.crt";

/// By this a phone knows what to do with it.
pub const TRUST_FILE_TYPE: &str = "application/x-x509-ca-cert";

/// The page about the energy of the home today. [`Time::path`] has the others.
///
/// [`Time::path`]: crate::page::Time::path
pub const ENERGY: &str = "/energy";

/// The page with what is in the calendars for the next days.
pub const DAYS: &str = "/days";

/// In front of the id of a list.
const LIST: &str = "/list/";

/// How many characters an entry can have that somebody writes on the page of a
/// list.
pub const LONGEST_ENTRY: usize = 200;

/// The page for signing out, and where its forms go.
pub const SIGN_OUT: &str = "/sign-out";

/// The page about what the hub has found and is not in the home yet.
pub const NEW_DEVICES: &str = "/new-devices";

/// The word that adds a device from there, in [`field::ACTION`]. Its id is in
/// [`field::ENTITY`].
pub const ADD: &str = "add";

/// The word that gives a device or a room another name, in
/// [`field::ACTION`].
pub const RENAME: &str = "rename";

/// The word that removes a room with nothing in it, in [`field::ACTION`].
pub const REMOVE_ROOM: &str = "remove_room";

/// The value of [`field::SURE`] when somebody has said yes.
pub const YES: &str = "yes";

/// The id of the question on the page of a device.
pub const ASK: &str = "ask";

/// The id of the part of a page that has the form for [`RENAME`].
pub const NAMES: &str = "names";

/// How many characters a name can have that somebody writes on a page. A name
/// that a device has given itself may be longer.
pub const LONGEST_NAME: usize = 100;

/// In front of the id of a device.
const DEVICE: &str = "/device/";

/// In front of the id of a room.
const ROOM: &str = "/room/";

/// In the address of the events, in front of the page they are for.
const FOR_THE_PAGE: &str = "page=";

/// Where a page with devices on it is.
///
/// Its forms go to it as well, except for those of the home, and lead back to
/// it. An id is in it with a `%` and two digits for every byte that an address
/// does not have as it is (RFC 3986, section 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    /// [`HOME`]. Its forms go to [`ACTION`].
    Home,
    /// The page of the device with this id.
    Device(String),
    /// The page of the room with this id.
    Room(String),
}

impl Address {
    /// The page at `path`, `None` if there is none that has devices.
    #[must_use]
    pub fn of(path: &str) -> Option<Self> {
        if path == HOME {
            return Some(Self::Home);
        }
        let (page, id): (fn(String) -> Self, _) = match path.strip_prefix(DEVICE) {
            Some(id) => (Self::Device, id),
            None => (Self::Room, path.strip_prefix(ROOM)?),
        };
        let id = decoded(id)?;
        (!id.is_empty()).then(|| page(id))
    }

    /// The page that asks for its events with `query`, the part of the address
    /// behind the `?`.
    #[must_use]
    pub fn of_events(query: Option<&str>) -> Option<Self> {
        query.map_or(Some(Self::Home), |query| {
            Self::of(query.strip_prefix(FOR_THE_PAGE)?)
        })
    }

    /// The path of the page.
    #[must_use]
    pub fn path(&self) -> String {
        match self {
            Self::Home => HOME.to_owned(),
            Self::Device(id) => format!("{DEVICE}{}", encoded(id)),
            Self::Room(id) => format!("{ROOM}{}", encoded(id)),
        }
    }

    /// Where the forms of the page go.
    #[must_use]
    pub fn forms(&self) -> String {
        match self {
            Self::Home => ACTION.to_owned(),
            Self::Device(_) | Self::Room(_) => self.path(),
        }
    }

    /// Where the page gets its events from.
    #[must_use]
    pub fn events(&self) -> String {
        match self {
            Self::Home => EVENTS.to_owned(),
            Self::Device(_) | Self::Room(_) => {
                format!("{EVENTS}?{FOR_THE_PAGE}{}", self.path())
            }
        }
    }
}

/// `id` as a part of an address.
fn encoded(id: &str) -> String {
    let mut encoded = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            // Writing to a string does not fail.
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// The id behind a part of an address, `None` if it is not written the way
/// [`encoded`] writes it: one page has one address.
fn decoded(part: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(part.len());
    let mut rest = part.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(if byte == b'%' {
            let mut digit = || char::from(rest.next()?).to_digit(16);
            let (high, low) = (digit()?, digit()?);
            u8::try_from(16 * high + low).ok()?
        } else {
            byte
        });
    }
    let id = String::from_utf8(bytes).ok()?;
    (encoded(&id) == part).then_some(id)
}

/// The names of the fields in the forms.
pub mod field {
    /// The id of the device.
    pub const ENTITY: &str = "entity";
    /// What to do: one of the actions of a tile
    /// ([`crate::viewmodel::ActionKind::from_word`]), or something else that the
    /// page of a device offers ([`crate::control::Wish::read`]).
    pub const ACTION: &str = "action";
    /// How much, or which one: for what the page of a device offers.
    pub const VALUE: &str = "value";
    /// Where the other one of two temperatures is by the page. A thermostat is
    /// told both at once.
    pub const OTHER: &str = "other";
    /// The id of something that has its name in the question before it closes.
    /// It is there once for each of them, and nothing else closes with them but
    /// the blinds.
    pub const NAMED: &str = "named";
    /// The code of a lock. It is for the lock alone: a server hands it on, and
    /// writes it down nowhere.
    pub const CODE: &str = "code";
    /// The answer to the question of a page ([`crate::viewmodel::asks_first`]).
    /// Without [`YES`](super::YES) in it nothing opens.
    pub const SURE: &str = "sure";
    /// The form token the server gave with the page.
    pub const TOKEN: &str = "token";
    /// The name of the person who signs in, or another one for a device or a
    /// room, or what a new entry of a list says.
    pub const NAME: &str = "name";
    /// The id of an entry of a list.
    pub const ENTRY: &str = "entry";
    /// The id of the room a device is to be in, empty for none.
    pub const ROOM: &str = "room";
    /// The name of a room that is to be made for a device, if it is not empty.
    pub const NEW_ROOM: &str = "new-room";
    /// Whether what belongs to the same device goes to that room as well. A
    /// form without this field means that it does not.
    pub const OTHERS: &str = "others";
    /// The password of the person who signs in.
    pub const PASSWORD: &str = "password";
}

/// Where the page of the list `id` is, and where its forms go. The id is that of
/// `todo.<id>`.
#[must_use]
pub fn list_at(id: &str) -> String {
    format!("{LIST}{id}")
}

/// The id of the list whose page is at `path`.
#[must_use]
pub fn list_of(path: &str) -> Option<&str> {
    let id = path.strip_prefix(LIST)?;
    let is_letter = |letter: u8| letter.is_ascii_lowercase() || b"0123456789_".contains(&letter);
    (!id.is_empty() && id.bytes().all(is_letter)).then_some(id)
}

/// What somebody can do on the page of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListWish {
    /// One more entry.
    Add,
    TickOff,
    PutBack,
    Remove,
    /// Everything that is ticked off.
    RemoveDone,
}

impl ListWish {
    pub const ALL: [Self; 5] = [
        Self::Add,
        Self::TickOff,
        Self::PutBack,
        Self::Remove,
        Self::RemoveDone,
    ];

    /// The word for it in a form ([`field::ACTION`]).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::TickOff => "tick-off",
            Self::PutBack => "put-back",
            Self::Remove => "remove",
            Self::RemoveDone => "remove-done",
        }
    }

    /// What `word` from a form asks for.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.word() == word)
    }
}

/// Where somebody can sign out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignOut {
    /// In the browser that asks for it.
    Here,
    /// In every browser there is.
    Everywhere,
}

impl SignOut {
    /// Both of them, in the order of the page.
    pub const ALL: [Self; 2] = [Self::Here, Self::Everywhere];

    /// The word for it in a form ([`field::ACTION`]).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Here => "here",
            Self::Everywhere => "everywhere",
        }
    }

    /// What `word` from a form asks for.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.word() == word)
    }
}

/// A header: name and value.
pub type Header = (&'static str, &'static str);

/// The headers of every page.
///
/// The Content-Security-Policy allows what the pages use and nothing else:
/// files, the script's requests and forms, all of the home itself. No script
/// or style stands in a page, so none is allowed there, and no other page may
/// show one of these in a frame.
///
/// `Referrer-Policy` is `same-origin` and not `no-referrer`: with that one a
/// browser sends `Origin: null` with a form (Fetch, "append a request
/// `Origin` header"), and a server that compares `Origin` with its own
/// address would refuse its own page.
///
/// A page has the form token of one person in it and is out of date a moment
/// later, so nothing on the way may keep it.
pub const PAGE_HEADERS: &[Header] = &[
    ("Content-Type", "text/html; charset=utf-8"),
    (
        "Content-Security-Policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
         connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
    ),
    ("Referrer-Policy", "same-origin"),
    ("X-Content-Type-Options", "nosniff"),
    ("Cache-Control", "no-store"),
];

/// The headers of the stream at [`EVENTS`].
///
/// `X-Accel-Buffering` is for nginx in front of the home. It collects an answer
/// before it passes it on, unless the answer asks for something else, and an
/// event is much too small for that: the page would hear nothing.
pub const EVENT_HEADERS: &[Header] = &[
    ("Content-Type", "text/event-stream"),
    ("X-Content-Type-Options", "nosniff"),
    ("Cache-Control", "no-store"),
    ("X-Accel-Buffering", "no"),
];

/// A file that belongs to the pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// What it is, for the header `Content-Type`.
    pub content_type: &'static str,
    /// What is in it.
    pub body: Cow<'static, str>,
}

impl File {
    /// The headers of the file. A browser may keep it for a year without
    /// asking: another content has another address.
    #[must_use]
    pub const fn headers(&self) -> [Header; 3] {
        [
            ("Content-Type", self.content_type),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "public, max-age=31536000, immutable"),
        ]
    }
}

const CSS: &str = "text/css; charset=utf-8";

const STYLE_SHEET: &str = include_str!("../assets/portal.css");
const SCRIPT: &str = include_str!("../assets/portal.js");
const ICON: &str = include_str!("../assets/icon.svg");

const STYLE_SHEET_VERSION: u64 = version(STYLE_SHEET);
const SCRIPT_VERSION: u64 = version(SCRIPT);
const ICON_VERSION: u64 = version(ICON);

/// The file at `address`, `None` if there is none.
///
/// The colours of a home are a file as well, and its address says for which
/// accent colour. So the server need not know the theme to send it.
#[must_use]
pub fn file(address: &str) -> Option<File> {
    let whole = |content_type, body| File {
        content_type,
        body: Cow::Borrowed(body),
    };
    if address == style_sheet_address() {
        return Some(whole(CSS, STYLE_SHEET));
    }
    if address == script_address() {
        return Some(whole("text/javascript; charset=utf-8", SCRIPT));
    }
    if address == icon_address() {
        return Some(whole("image/svg+xml", ICON));
    }
    let digits = address
        .strip_prefix("/assets/colours-")?
        .split('-')
        .next()?;
    let (known, body) = colours(Colour::from_hex(&format!("#{digits}"))?);
    (address == known).then_some(File {
        content_type: CSS,
        body: Cow::Owned(body),
    })
}

/// Where the style sheet of the pages is.
pub(crate) fn style_sheet_address() -> String {
    format!("/assets/portal-{STYLE_SHEET_VERSION:016x}.css")
}

/// Where the script of the home's page is.
pub(crate) fn script_address() -> String {
    format!("/assets/portal-{SCRIPT_VERSION:016x}.js")
}

/// Where the picture for the tab of the browser is.
pub(crate) fn icon_address() -> String {
    format!("/assets/icon-{ICON_VERSION:016x}.svg")
}

/// Where the colours of a theme are.
pub(crate) fn colours_address(theme: &Theme) -> String {
    colours(theme.palette(Mode::Light).accent).0
}

/// The colours for an accent colour as variables of a style sheet, the light
/// look first and the dark one for a device that is set to it, and the
/// address of that file.
fn colours(accent: Colour) -> (String, String) {
    let variables = |mode| {
        let look = Palette::new(accent, mode);
        let [warm, white, cold] = WHITES;
        let [sun, battery, grid] = sources(mode);
        [
            ("page", look.page),
            ("tile", look.tile),
            ("tile-on", look.tile_on),
            ("well", look.well),
            ("line", look.line),
            ("edge", look.edge),
            ("ink", look.ink),
            ("quiet", look.quiet),
            ("accent", look.accent),
            ("on-accent", look.on_accent),
            ("alarm", look.alarm),
            ("on-alarm", look.on_alarm),
            ("warm", warm),
            ("white", white),
            ("cold", cold),
            ("sun", sun),
            ("battery", battery),
            ("grid", grid),
        ]
        .map(|(name, colour)| format!("--{name}: {colour};"))
        .join(" ")
    };
    let body = format!(
        ":root {{ {} }}\n@media (prefers-color-scheme: dark) {{ :root {{ {} }} }}\n",
        variables(Mode::Light),
        variables(Mode::Dark),
    );
    let accent = accent.to_string();
    let digits = accent.trim_start_matches('#');
    let address = format!("/assets/colours-{digits}-{:016x}.css", version(&body));
    (address, body)
}

/// A number that is another one when the content of a file is another one:
/// FNV-1a with 64 bits. It tells versions apart, nothing more.
const fn version(content: &str) -> u64 {
    let bytes = content.as_bytes();
    let mut hash = 0xcbf2_9ce4_8422_2325;
    let mut at = 0;
    while at < bytes.len() {
        hash ^= bytes[at] as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        at += 1;
    }
    hash
}
