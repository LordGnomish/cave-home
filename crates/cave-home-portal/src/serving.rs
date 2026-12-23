// SPDX-License-Identifier: Apache-2.0
//! What the server that sends the pages has to know: addresses, the fields of
//! the forms, headers and files.
//!
//! | request | answer |
//! |---|---|
//! | `GET` [`HOME`] | [`Pages::home`], with [`PAGE_HEADERS`] |
//! | `POST` [`ACTION`] with [`field::ENTITY`], [`field::ACTION`], [`field::TOKEN`] | `303 See Other` to [`HOME`] as soon as the device has been told, or [`Pages::problem`] with [`Problem::status`] |
//! | `GET` [`EVENTS`] | the events of [`crate::live`], with [`EVENT_HEADERS`] |
//! | `GET` [`SIGN_IN`] | [`Pages::sign_in`], with [`PAGE_HEADERS`] |
//! | `POST` [`SIGN_IN`] with [`field::NAME`], [`field::PASSWORD`], [`field::TOKEN`] | `303 See Other` to [`HOME`], or back to [`SIGN_IN`], where [`Pages::sign_in`] says once what was wrong |
//! | `GET` of an address [`file()`] knows | the file, with [`File::headers`]; without a sign-in, the page for signing in needs them too |
//!
//! Somebody who has to sign in first is sent to [`SIGN_IN`] with `303 See
//! Other`, from [`HOME`], [`ACTION`] and [`EVENTS`] alike: the script of the
//! page follows and opens the sign-in. It makes no difference whether a form
//! comes from the script or from the browser itself; the answer is the same.
//!
//! No page is the answer to a password: a browser could not go back to it
//! later. There is one exception. A browser that keeps no cookies cannot be
//! told on the next page what was wrong, so it gets that page as the answer,
//! with `403 Forbidden`.
//!
//! [`Pages::home`]: crate::page::Pages::home
//! [`Pages::sign_in`]: crate::page::Pages::sign_in
//! [`Pages::problem`]: crate::page::Pages::problem
//! [`Problem::status`]: crate::page::Problem::status

use crate::palette::{Colour, Palette};
use crate::theme::{Mode, Theme};
use std::borrow::Cow;

/// The page of the home.
pub const HOME: &str = "/";

/// Where the buttons of the tiles go.
pub const ACTION: &str = "/action";

/// The changes while a page is open.
pub const EVENTS: &str = "/events";

/// The page for signing in, and where its form goes.
pub const SIGN_IN: &str = "/sign-in";

/// The page about the encrypted connection ([`crate::trust`]). Anybody can open it.
pub const TRUST: &str = "/certificate";

/// The file that is loaded there: the certificate of the authority of the home, with
/// the type [`TRUST_FILE_TYPE`].
pub const TRUST_FILE: &str = "/certificate/cave-home.crt";

/// By this a phone knows what to do with it.
pub const TRUST_FILE_TYPE: &str = "application/x-x509-ca-cert";

/// The names of the fields in the forms.
pub mod field {
    /// The id of the device.
    pub const ENTITY: &str = "entity";
    /// What to do, as [`crate::viewmodel::ActionKind::from_word`] reads it.
    pub const ACTION: &str = "action";
    /// The form token the server gave with the page.
    pub const TOKEN: &str = "token";
    /// The name of the person who signs in.
    pub const NAME: &str = "name";
    /// The password of the person who signs in.
    pub const PASSWORD: &str = "password";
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
pub const EVENT_HEADERS: &[Header] = &[
    ("Content-Type", "text/event-stream"),
    ("X-Content-Type-Options", "nosniff"),
    ("Cache-Control", "no-store"),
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
