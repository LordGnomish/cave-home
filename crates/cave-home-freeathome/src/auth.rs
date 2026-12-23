// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! Authentication for the SysAP local API.
//!
//! The System Access Point takes a user name and a password with every request,
//! as HTTP Basic credentials. The name is not the one a person signs in with:
//! the free@home app shows it on the page about the local API
//! (<https://developer.eu.mybuildings.abb.com/fah_local>).

use std::fmt;

use base64::Engine as _;

/// A username + password pair for HTTP Basic authentication.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    username: String,
    password: String,
}

/// Without the password.
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl Credentials {
    /// Build credentials from a username and password.
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
        }
    }

    /// The configured username.
    pub fn username(&self) -> &str {
        &self.username
    }

    /// The full `Authorization` header value, e.g. `"Basic dXNlcjpwYXNz"`.
    pub fn basic_auth_header_value(&self) -> String {
        let raw = format!("{}:{}", self.username, self.password);
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw.as_bytes());
        format!("Basic {encoded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_header_known_vector() {
        let c = Credentials::new("user", "pass");
        assert_eq!(c.basic_auth_header_value(), "Basic dXNlcjpwYXNz");
    }

    #[test]
    fn basic_header_empty_password() {
        let c = Credentials::new("installer", "");
        assert_eq!(c.basic_auth_header_value(), "Basic aW5zdGFsbGVyOg==");
    }

    #[test]
    fn username_accessor() {
        let c = Credentials::new("admin", "secret");
        assert_eq!(c.username(), "admin");
    }

    #[test]
    fn the_password_is_not_shown() {
        let text = format!("{:?}", Credentials::new("example-user", "example-word"));
        assert!(text.contains("example-user"));
        assert!(!text.contains("example-word"), "{text}");
    }
}
