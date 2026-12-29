// SPDX-License-Identifier: Apache-2.0
//! Why a certificate cannot be used, as sentences for the person at the hub. What
//! is in a key is in none of them.

use std::io;
use std::path::PathBuf;
use thiserror::Error;
use time::OffsetDateTime;

#[derive(Debug, Error)]
pub enum Trouble {
    #[error("`{}`, a file for the certificate of your home, cannot be read ({why})", .0.display(), why = .1)]
    Unreadable(PathBuf, io::Error),
    #[error(
        "there is no certificate in `{}`: it begins with `-----BEGIN CERTIFICATE-----`",
        .0.display()
    )]
    NoCertificate(PathBuf),
    #[error("there is no key in `{}`: it begins with `-----BEGIN PRIVATE KEY-----`", .0.display())]
    NoKey(PathBuf),
    #[error("the key in `{}` is locked with a password, and your home needs one without", .0.display())]
    LockedKey(PathBuf),
    #[error("the key in `{}` does not belong to the certificate in `{}`", key.display(), certificate.display())]
    Different { certificate: PathBuf, key: PathBuf },
    #[error("the certificate in `{}` cannot be used ({why})", .0.display(), why = .1)]
    Unusable(PathBuf, String),
    #[error("the certificate in `{}` ended on {when}", .0.display(), when = .1.date())]
    Ended(PathBuf, OffsetDateTime),
    #[error(
        "`{}` is not there any more, and with it what your phones trust: put a saved copy back \
         and start your home again; without one, delete `{}` before you start it, and set up each \
         phone once more",
        key.display(), certificate.display()
    )]
    KeyIsGone { certificate: PathBuf, key: PathBuf },
    #[error("nothing can be kept in the folder `{}` ({why}): make it writable for cave-home", .0.display(), why = .1)]
    Folder(PathBuf, io::Error),
    #[error("this computer could not make a certificate ({0})")]
    NotMade(String),
}

impl From<rcgen::Error> for Trouble {
    fn from(error: rcgen::Error) -> Self {
        Self::NotMade(error.to_string())
    }
}
