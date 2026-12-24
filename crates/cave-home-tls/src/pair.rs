// SPDX-License-Identifier: Apache-2.0
//! A certificate with its key.

use crate::files;
use crate::name::Name;
use crate::provider::provider;
use crate::trouble::Trouble;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::sign::CertifiedKey;
use std::fmt;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use time::OffsetDateTime;
use x509_parser::extensions::GeneralName;
use x509_parser::prelude::{FromDer, X509Certificate};

/// The two files that a household brings, in PEM: `ssl_certificate` and `ssl_key`
/// of Home Assistant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    /// The certificate of the home, and behind it those that lead to one that
    /// phones know.
    pub certificate: PathBuf,
    pub key: PathBuf,
}

/// A certificate that can be shown.
#[derive(Clone)]
pub struct Pair {
    pub(crate) shown: Arc<CertifiedKey>,
    names: Vec<Name>,
    /// Who has signed it, as it stands there, in DER.
    issuer: Vec<u8>,
    begins: OffsetDateTime,
    ends: OffsetDateTime,
}

/// Shows whose it is, and nothing of the key.
impl fmt::Debug for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pair")
            .field("names", &self.names)
            .field("ends", &self.ends)
            .finish_non_exhaustive()
    }
}

impl Pair {
    /// Reads those in `files`.
    ///
    /// # Errors
    /// One of them cannot be read or used, or they do not belong together. Whether
    /// the certificate has ended is not looked at.
    pub fn read(files: &Files) -> Result<Self, Trouble> {
        let text = files::read(&files.certificate)?;
        let mut text = text.as_slice();
        let no_certificate = |_| Trouble::NoCertificate(files.certificate.clone());
        let chain = rustls_pemfile::certs(&mut text);
        let chain: Vec<_> = chain.collect::<Result<_, _>>().map_err(no_certificate)?;
        let text = files::read(&files.key)?;
        let key = key_in(&text, &files.key)?;
        Self::of(&chain, key, files)
    }

    /// [`read`](Self::read) for somebody who wants to show it `now`.
    ///
    /// # Errors
    /// As there, and also if the certificate has ended.
    pub fn read_in_time(files: &Files, now: SystemTime) -> Result<Self, Trouble> {
        let pair = Self::read(files)?;
        if pair.has_ended(now) {
            return Err(Trouble::Ended(files.certificate.clone(), pair.ends));
        }
        Ok(pair)
    }

    /// `chain` with its `key`, which stand in `files`.
    pub(crate) fn of(
        chain: &[CertificateDer<'static>],
        key: PrivateKeyDer<'static>,
        files: &Files,
    ) -> Result<Self, Trouble> {
        let path = &files.certificate;
        let first = chain.first();
        let first = first.ok_or_else(|| Trouble::NoCertificate(path.clone()))?;
        let unusable = |error: String| Trouble::Unusable(path.clone(), error);
        let (_, read) =
            X509Certificate::from_der(first).map_err(|error| unusable(error.to_string()))?;
        let validity = read.validity();
        let (begins, ends) = (
            validity.not_before.to_datetime(),
            validity.not_after.to_datetime(),
        );
        let names = names_in(&read);
        let issuer = read.issuer().as_raw().to_vec();
        let shown = CertifiedKey::from_der(chain.to_vec(), key, &provider());
        let shown = shown.map_err(|error| match error {
            rustls::Error::InconsistentKeys(_) => Trouble::Different {
                certificate: path.clone(),
                key: files.key.clone(),
            },
            error => unusable(error.to_string()),
        })?;
        Ok(Self {
            shown: Arc::new(shown),
            names,
            issuer,
            begins,
            ends,
        })
    }

    /// The names and addresses it is for.
    #[must_use]
    pub fn names(&self) -> &[Name] {
        &self.names
    }

    /// The certificate itself, without its key.
    #[must_use]
    pub fn certificate(&self) -> &[u8] {
        self.shown.cert.first().map_or(&[], |first| first.as_ref())
    }

    pub(crate) fn issuer(&self) -> &[u8] {
        &self.issuer
    }

    pub(crate) const fn begins(&self) -> OffsetDateTime {
        self.begins
    }

    pub(crate) const fn ends(&self) -> OffsetDateTime {
        self.ends
    }

    pub(crate) fn has_ended(&self, now: SystemTime) -> bool {
        self.ends < now
    }
}

/// The key in `text`, the content of the file at `path`.
fn key_in(text: &[u8], path: &Path) -> Result<PrivateKeyDer<'static>, Trouble> {
    let mut reader = text;
    if let Ok(Some(key)) = rustls_pemfile::private_key(&mut reader) {
        return Ok(key);
    }
    let has = |words: &str| {
        let words = words.as_bytes();
        text.windows(words.len()).any(|part| part == words)
    };
    let path = path.to_owned();
    if has("BEGIN ENCRYPTED PRIVATE KEY") || has("Proc-Type: 4,ENCRYPTED") {
        return Err(Trouble::LockedKey(path));
    }
    Err(Trouble::NoKey(path))
}

/// The names in `certificate`. What stands in its subject is no name for a browser
/// (RFC 9110, section 4.3.4).
fn names_in(certificate: &X509Certificate<'_>) -> Vec<Name> {
    let names = certificate.subject_alternative_name().ok().flatten();
    let names = names.iter().flat_map(|names| &names.value.general_names);
    names
        .filter_map(|name| match name {
            GeneralName::DNSName(name) => name.parse().ok(),
            GeneralName::IPAddress(bytes) => address_in(bytes).map(Name::from),
            _ => None,
        })
        .collect()
}

pub fn address_in(bytes: &[u8]) -> Option<IpAddr> {
    let v4 = <[u8; 4]>::try_from(bytes).map(IpAddr::from);
    let v6 = || <[u8; 16]>::try_from(bytes).map(IpAddr::from);
    v4.or_else(|_| v6()).ok()
}
