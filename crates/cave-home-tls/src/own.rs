// SPDX-License-Identifier: Apache-2.0
//! The certificate a home makes for itself.

use crate::authority::{Authority, key_of};
use crate::files::{self, FOLDER};
use crate::name::Name;
use crate::pair::{Files, Pair};
use crate::trouble::Trouble;
use rcgen::{KeyPair, date_time_ymd};
use rustls::pki_types::PrivateKeyDer;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use time::{Duration, OffsetDateTime};

const CERTIFICATE: &str = "home.crt";
const KEY: &str = "home.key";

/// How long one lasts. Apple's systems take one of up to 825 days from an authority
/// that a person has installed (<https://support.apple.com/en-us/103769>).
const LASTS: Duration = Duration::days(397);

/// So long before its end there is a new one.
const BEFORE_THE_END: Duration = Duration::days(30);

/// It begins this long ago, for phones whose clock is behind.
const BEFORE_NOW: Duration = Duration::days(1);

/// So long lasts one that a hub makes before it knows the date: as long as Apple
/// allows, less a day. A hub without the internet may never know it.
const LASTS_WITHOUT_A_DATE: Duration = Duration::days(824);

/// No hub has had this program before this day. One without a battery for its clock
/// starts in 1970, and has the right date when it has asked in the network.
const FIRST_DAY: (i32, u8, u8) = (2026, 12, 1);

/// The authority of the home, and the certificate that the hub has from it.
pub struct Own {
    authority: Authority,
    /// It stays the same: a device that remembers it goes on when the certificate
    /// is another one.
    key: KeyPair,
    current: Option<Pair>,
    /// Where they are kept, `None` if they are for this run only.
    folder: Option<PathBuf>,
    /// The names that it could not have, as told last.
    left_out: Vec<Name>,
}

impl Own {
    /// What is in `data_dir`, or new.
    pub fn load_or_create(data_dir: &Path, names: &[Name]) -> Result<Self, Trouble> {
        let authority = Authority::load_or_create(data_dir, names)?;
        let folder = data_dir.join(FOLDER);
        let path = folder.join(KEY);
        let kept = files::read_if_there(&path)?;
        // Nobody has to install this one, so a damaged one is replaced.
        let kept = kept.and_then(|text| key_of(&text, &path).ok());
        let key = if let Some(key) = kept {
            key
        } else {
            let key = KeyPair::generate()?;
            files::keep(&folder, KEY, &key.serialize_pem())?;
            key
        };
        let files = Files {
            certificate: folder.join(CERTIFICATE),
            key: path,
        };
        // One from an authority that the household has replaced is known to no phone.
        let current = Pair::read(&files).ok();
        let current = current.filter(|current| authority.has_signed(current));
        Ok(Self {
            authority,
            key,
            current,
            folder: Some(folder),
            left_out: Vec::new(),
        })
    }

    /// Those that are not kept.
    pub fn for_now(names: &[Name]) -> Result<Self, Trouble> {
        Ok(Self {
            authority: Authority::for_now(names)?,
            key: KeyPair::generate()?,
            current: None,
            folder: None,
            left_out: Vec::new(),
        })
    }

    pub const fn authority(&self) -> &Authority {
        &self.authority
    }

    /// The certificate for a home called `names`: the one there is, or a new one if
    /// that is for others or near its end. What there is to say is told to `say`, but
    /// nothing about the names that somebody has `written`.
    pub fn certificate(
        &mut self,
        names: &[Name],
        written: &[Name],
        now: SystemTime,
        mut say: impl FnMut(String),
    ) -> Result<Pair, Trouble> {
        let (mut names, mut left_out): (Vec<Name>, Vec<Name>) = names
            .iter()
            .cloned()
            .partition(|name| self.authority.permits(name));
        names.sort();
        names.dedup();
        left_out.retain(|name| !written.contains(name));
        if !left_out.is_empty() && left_out != self.left_out {
            let names: Vec<String> = left_out.iter().map(|name| format!("`{name}`")).collect();
            say(format!(
                "phones that trust your home do not trust it as {}, because that is no name or \
                 address inside a home: use another one for the encrypted page",
                names.join(" or ")
            ));
        }
        self.left_out = left_out;
        let (year, month, day) = FIRST_DAY;
        let first = date_time_ymd(year, month, day);
        let has_no_date = first > now;
        let now = OffsetDateTime::from(now).max(first);
        if let Some(current) = &self.current {
            // It may have more: after a power cut the hub is often there before its
            // router, and has no address for a while.
            let has_all = names.iter().all(|name| current.names().contains(name));
            let is_in_time = current.begins() <= now && now < current.ends() - BEFORE_THE_END;
            if has_all && (is_in_time || has_no_date) {
                return Ok(current.clone());
            }
        }
        let begins = now - BEFORE_NOW;
        let lasts = if has_no_date {
            LASTS_WITHOUT_A_DATE
        } else {
            LASTS
        };
        let made = self
            .authority
            .sign(&self.key, &names, [begins, begins + lasts])?;
        let folder = self.folder.clone().unwrap_or_default();
        let files = Files {
            certificate: folder.join(CERTIFICATE),
            key: folder.join(KEY),
        };
        let key = PrivateKeyDer::Pkcs8(self.key.serialize_der().into());
        let made_of = Pair::of(&[made.der().clone()], key, &files)?;
        if self.folder.is_some() {
            // Without it on the disk there is another one after the next start.
            if let Err(trouble) = files::keep(&folder, CERTIFICATE, &made.pem()) {
                say(trouble.to_string());
            }
        }
        self.current = Some(made_of.clone());
        Ok(made_of)
    }
}
