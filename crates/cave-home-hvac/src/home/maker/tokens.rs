// SPDX-License-Identifier: Apache-2.0
//! What shows the maker that somebody has allowed the home to ask.

use super::super::files;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::path::Path;

/// The file in the data folder, for its owner only.
pub const FILE_NAME: &str = "heat-pump-sign-in.json";

/// Something that is in no line of a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub const fn new(secret: String) -> Self {
        Self(secret)
    }

    pub fn show(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// For whom they are.
    pub client_id: String,
    /// What goes with every question.
    pub access: Secret,
    /// What brings a new one of those.
    pub refresh: Secret,
    /// Until when the first one is good, in seconds since 1970.
    pub until: i64,
    /// The maker does not take them any more.
    #[serde(default)]
    pub has_ended: bool,
}

/// What the maker answers when it hands them out (RFC 6749, 5.1).
#[derive(Deserialize)]
pub struct Granted {
    access_token: Secret,
    #[serde(default)]
    refresh_token: Option<Secret>,
    #[serde(default)]
    expires_in: Option<i64>,
}

/// How long one is good if the maker does not say. It is an hour as far as
/// known.
const USUALLY: i64 = 3600;

impl Tokens {
    /// Those that the maker has `granted` at `now`. `before` is the refresh
    /// token until now, which stays if there is no new one (RFC 6749, 6).
    pub fn of(client_id: &str, granted: Granted, before: Option<Secret>, now: i64) -> Option<Self> {
        let lasts = granted.expires_in.unwrap_or(USUALLY).clamp(60, 24 * 3600);
        Some(Self {
            client_id: client_id.to_owned(),
            access: granted.access_token,
            refresh: granted.refresh_token.or(before)?,
            until: now + lasts,
            has_ended: false,
        })
    }

    /// Those in the file at `path`, if they are for `client_id` and good for
    /// something.
    pub fn read(path: &Path, client_id: &str) -> Option<Self> {
        Self::saved(path, client_id).filter(|tokens| !tokens.has_ended)
    }

    /// The same, also if they have ended.
    pub fn saved(path: &Path, client_id: &str) -> Option<Self> {
        let content = files::read(path).ok()??;
        let tokens: Self = serde_json::from_slice(&content).ok()?;
        (tokens.client_id == client_id).then_some(tokens)
    }

    /// Whether there are some in the file at `path`, for whomever.
    pub fn are_in(path: &Path) -> bool {
        let content = files::read(path).ok().flatten();
        content.is_some_and(|content| serde_json::from_slice::<Self>(&content).is_ok())
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        files::write(path, &serde_json::to_vec(self)?)
    }
}
