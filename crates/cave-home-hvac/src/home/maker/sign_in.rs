// SPDX-License-Identifier: Apache-2.0
//! Signing in with the maker, once, in a browser.
//!
//! OAuth 2 with an authorization code and PKCE (RFC 6749, 4.1, and RFC 7636).
//! The home never sees the password. The browser comes back with a code that is
//! worth nothing without what only this sign-in knows.

use super::super::files;
use super::api::{Trouble, client, grant};
use super::tokens::{self, Secret, Tokens};
use super::{MakerSettings, NoMaker};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Client, Url};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom as _, SystemRandom};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, timeout, timeout_at};

/// What the home wants to be allowed: to look and to set, and to do so without
/// somebody signing in every hour.
const SCOPE: &str = "IoT offline_access";

/// A browser asks with less than this, and quickly.
const LONGEST_REQUEST: usize = 8 * 1024;
const SLOWEST_REQUEST: Duration = Duration::from_secs(5);

/// Why somebody is not signed in. The sentences are for that person.
#[derive(Debug, Error)]
pub enum SignInError {
    #[error(transparent)]
    NoMaker(#[from] NoMaker),
    #[error(
        "this is not the address that the page of the maker has led to — copy all of it, out of \
         the browser in which you have just signed in"
    )]
    NotTheAnswer,
    #[error("the maker has not allowed it — begin once more, and agree at the end")]
    NotAllowed,
    #[error("this took too long, or it was used already — begin once more")]
    TooLate,
    #[error("the maker of the heat pump cannot be reached — check your internet connection")]
    Away,
    #[error(
        "the maker does not take this sign-in — see whether the `client_id` and the address to go \
         back to are the same in your settings and on the maker's page for developers, and begin \
         once more"
    )]
    Odd,
    #[error("the sign-in cannot be saved ({0}) — check the disk of your home")]
    NotSaved(io::Error),
    #[error("nobody has signed in")]
    Nobody,
}

/// A sign-in that has begun.
#[derive(Debug)]
pub struct SignIn {
    http: Client,
    address: Secret,
    client_id: String,
    redirect: String,
    token: String,
    file: PathBuf,
    /// What only this sign-in knows (`code_verifier`).
    verifier: Secret,
    /// What the answer to this sign-in, and no other, brings along (`state`).
    state: Secret,
}

impl SignIn {
    /// Begin to sign in for the maker in `settings`. What comes of it is saved in
    /// `data_dir`, the data folder of the home.
    ///
    /// # Errors
    /// [`SignInError::NoMaker`]: something is missing in `settings`.
    pub fn begin(settings: &MakerSettings, data_dir: &Path) -> Result<Self, SignInError> {
        settings.check()?;
        let verifier = random()?;
        let state = random()?;
        let challenge = digest(&SHA256, verifier.show().as_bytes());
        let address = Url::parse_with_params(
            &settings.servers.authorize,
            [
                ("response_type", "code"),
                ("client_id", &settings.client_id),
                ("redirect_uri", &settings.redirect),
                ("scope", SCOPE),
                ("state", state.show()),
                ("code_challenge", &URL_SAFE_NO_PAD.encode(challenge)),
                ("code_challenge_method", "S256"),
            ],
        );
        let address = address.map_err(|_| NoMaker::Address(settings.servers.authorize.clone()))?;
        Ok(Self {
            http: client().map_err(|_| NoMaker::NoWay)?,
            address: Secret::new(address.into()),
            client_id: settings.client_id.clone(),
            redirect: settings.redirect.clone(),
            token: settings.servers.token.clone(),
            file: settings.tokens_in(data_dir),
            verifier,
            state,
        })
    }

    /// The page of the maker that somebody has to open in a browser.
    #[must_use]
    pub fn address(&self) -> &str {
        self.address.show()
    }

    /// Take the address that the browser has come to after that. It may show no
    /// page: what counts is in the address, which a person copies.
    ///
    /// The adapter finds the sign-in by itself, within a minute if it runs
    /// already.
    ///
    /// # Errors
    /// Nobody is signed in, for this reason. After
    /// [`SignInError::NotTheAnswer`] and [`SignInError::Away`] the same sign-in
    /// can be tried again.
    pub async fn finish(&self, address: &str) -> Result<(), SignInError> {
        let query = address.trim().split_once('?').map(|(_, query)| query);
        let query = query.ok_or(SignInError::NotTheAnswer)?;
        let query = query.split('#').next().unwrap_or_default();
        // Only the part behind the `?` is of use, whatever the browser has made
        // of the rest.
        let mut url = Url::parse("http://localhost/").map_err(|_| SignInError::NotTheAnswer)?;
        url.set_query(Some(query));
        let find = |name: &str| {
            let mut pairs = url.query_pairs();
            pairs.find(|(known, _)| known == name)
        };
        let is_ours = find("state").is_some_and(|(_, state)| state == self.state.show());
        if !is_ours {
            return Err(SignInError::NotTheAnswer);
        }
        if find("error").is_some() {
            return Err(SignInError::NotAllowed);
        }
        let (_, code) = find("code").ok_or(SignInError::NotTheAnswer)?;
        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", &self.redirect),
            ("code_verifier", self.verifier.show()),
            ("code", &code),
        ];
        let granted = grant(&self.http, &self.token, &form).await;
        let granted = granted.map_err(|trouble| match trouble {
            Trouble::Refused => SignInError::TooLate,
            Trouble::NoTokens => SignInError::Odd,
            _ => SignInError::Away,
        })?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_or(0, super::super::extra::seconds);
        let tokens = Tokens::of(&self.client_id, granted, None, now);
        // Without the right to come back it would be over in an hour.
        let tokens = tokens.ok_or(SignInError::NotAllowed)?;
        tokens.write(&self.file).map_err(SignInError::NotSaved)
    }

    /// Wait on `listener` for the browser to come back, for as long as
    /// `patience`. The address of `listener` has to be the one in the settings
    /// ([`MakerSettings::redirect`]).
    ///
    /// # Errors
    /// Those of [`finish`](Self::finish), or [`SignInError::Nobody`].
    pub async fn listen(
        &self,
        listener: &TcpListener,
        patience: Duration,
    ) -> Result<(), SignInError> {
        let end = Instant::now() + patience;
        loop {
            let accepted = timeout_at(end, listener.accept()).await;
            let Ok((mut browser, _)) = accepted.map_err(|_| SignInError::Nobody)? else {
                // Somebody was gone again at once. This is no reason to turn
                // round as fast as possible.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let asked = timeout(SLOWEST_REQUEST, asked(&mut browser)).await;
            let Ok(Some(path)) = asked else { continue };
            if !path.contains('?') {
                // The little picture for the tab, say.
                say(&mut browser, "404 Not Found", "There is nothing here.").await;
                continue;
            }
            match self.finish(&path).await {
                Ok(()) => {
                    let done = "You are signed in. You can close this page.";
                    say(&mut browser, "200 OK", done).await;
                    return Ok(());
                }
                Err(why) => {
                    say(&mut browser, "400 Bad Request", &why.to_string()).await;
                    // Somebody else, or the right one once more.
                    if !matches!(why, SignInError::NotTheAnswer | SignInError::Away) {
                        return Err(why);
                    }
                }
            }
        }
    }
}

/// Whether somebody is signed in with the maker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedIn {
    /// Nobody has for this client, or somebody has signed out.
    Never,
    /// As far as the home knows.
    Yes,
    /// The maker does not take the sign-in any more. Somebody has to sign in again.
    Ended,
}

impl MakerSettings {
    /// The file with the sign-in, for a home with its data in `data_dir`.
    pub(super) fn tokens_in(&self, data_dir: &Path) -> PathBuf {
        let name = self.token_file.as_deref();
        data_dir.join(name.unwrap_or_else(|| Path::new(tokens::FILE_NAME)))
    }

    /// Whether somebody is signed in, by the file in `data_dir`, the data folder of
    /// the home. The maker is not asked.
    #[must_use]
    pub fn signed_in(&self, data_dir: &Path) -> SignedIn {
        match Tokens::saved(&self.tokens_in(data_dir), &self.client_id) {
            None => SignedIn::Never,
            Some(tokens) if tokens.has_ended => SignedIn::Ended,
            Some(_) => SignedIn::Yes,
        }
    }

    /// Forget the sign-in in `data_dir`, the data folder of the home.
    ///
    /// This is for somebody who does not agree any more that data goes to the maker.
    /// An adapter that runs asks nothing from then on. The client on the maker's page
    /// for developers stays, until somebody removes it there.
    ///
    /// Extra heat that is not over stays at the heat pump as well, until somebody
    /// signs in again or sets it there: whoever signs out switches it off before.
    ///
    /// # Errors
    /// The file cannot be removed, or is something else
    /// ([`InvalidData`](io::ErrorKind::InvalidData)): then it stays as it is.
    pub fn sign_out(&self, data_dir: &Path) -> io::Result<()> {
        let path = self.tokens_in(data_dir);
        // Somebody may have written the name of another file into the settings.
        if self.token_file.is_some() && path.exists() && !Tokens::are_in(&path) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        files::remove(&path)
    }
}

/// 32 bytes that nobody can guess, in letters that an address can have.
fn random() -> Result<Secret, NoMaker> {
    let mut bytes = [0; 32];
    let filled = SystemRandom::new().fill(&mut bytes);
    filled.map_err(|_| NoMaker::NoWay)?;
    Ok(Secret::new(URL_SAFE_NO_PAD.encode(bytes)))
}

/// What `browser` wants to see.
async fn asked(browser: &mut TcpStream) -> Option<String> {
    let mut request = Vec::new();
    let mut part = [0; 1024];
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let length = browser.read(&mut part).await.ok()?;
        if length == 0 || request.len() + length > LONGEST_REQUEST {
            return None;
        }
        request.extend_from_slice(&part[..length]);
    }
    let request = String::from_utf8(request).ok()?;
    let mut words = request.lines().next()?.split(' ');
    (words.next()? == "GET").then(|| words.next().map(str::to_owned))?
}

async fn say(browser: &mut TcpStream, status: &str, text: &str) {
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    // Whoever has gone away does not need it.
    let _ = timeout(SLOWEST_REQUEST, browser.write_all(answer.as_bytes())).await;
    let _ = browser.shutdown().await;
}
