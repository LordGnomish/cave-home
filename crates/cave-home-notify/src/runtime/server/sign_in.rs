// SPDX-License-Identifier: Apache-2.0
//! Who asks (<https://docs.ntfy.sh/publish/#authentication>).

use super::Server;
use super::params::Params;
use super::refusal::Refusal;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use std::net::IpAddr;

/// Somebody who asks for something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// With an account, whose sign-in had been made anew so many times.
    Account { name: String, changes: u64 },
    /// Somebody at this address.
    Nobody(IpAddr),
}

impl Caller {
    /// The name of the account.
    pub fn account(&self) -> Option<&str> {
        match self {
            Self::Account { name, .. } => Some(name),
            Self::Nobody(_) => None,
        }
    }

    /// What tells them from others. No name has a point or a colon in it.
    pub fn key(&self) -> String {
        match self {
            Self::Account { name, .. } => name.clone(),
            Self::Nobody(address) => address.to_string(),
        }
    }
}

impl Server {
    /// Who has sent `request` from the address `from`.
    ///
    /// # Errors
    /// There is a sign-in with it, and it is not right.
    pub async fn sign_in(&self, request: &Params<'_>, from: IpAddr) -> Result<Caller, Refusal> {
        let given = match request.query(&["authorization", "auth"]) {
            // The whole header, for whom cannot send one.
            Some(text) => {
                let text = URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok();
                Some(text.and_then(|text| String::from_utf8(text).ok()))
            }
            None => request.get(&["authorization"]).map(Some),
        };
        let Some(given) = given else {
            return Ok(Caller::Nobody(from));
        };
        self.may_try(from)?;
        let name = match given {
            Some(given) => self.whose(&given).await,
            None => None,
        };
        let Some(name) = name else {
            self.count_wrong(from);
            return Err(Refusal::wrong_sign_in());
        };
        let changes = self.accounts.changes(&name);
        Ok(Caller::Account { name, changes })
    }

    /// The account that the header `given` belongs to.
    async fn whose(&self, given: &str) -> Option<String> {
        let (kind, value) = given.trim().split_once(' ')?;
        let value = value.trim();
        if kind.eq_ignore_ascii_case("bearer") {
            return self.accounts.of_token(value);
        }
        if !kind.eq_ignore_ascii_case("basic") {
            return None;
        }
        let text = String::from_utf8(STANDARD.decode(value).ok()?).ok()?;
        let (name, password) = text.split_once(':')?;
        if name.is_empty() {
            return self.accounts.of_token(password);
        }
        let is_right = self.accounts.is_password(name, password).await;
        is_right.then(|| name.to_owned())
    }

    /// Whether somebody at `from` may try another sign-in.
    pub fn may_try(&self, from: IpAddr) -> Result<(), Refusal> {
        let (key, now) = (from.to_string(), self.tick());
        let wait = self.wrong_sign_ins.lock().wait(&key, now);
        if wait == 0 {
            Ok(())
        } else {
            let text = "too many wrong sign-ins";
            Err(Refusal::too_many(42909, text, Some(wait)))
        }
    }

    /// One wrong sign-in more from `from`.
    pub fn count_wrong(&self, from: IpAddr) {
        let now = self.tick();
        let mut wrong = self.wrong_sign_ins.lock();
        if wrong.known() > self.limits.connections {
            wrong.forget_rested(now);
        }
        wrong.take(&from.to_string(), now);
    }
}
