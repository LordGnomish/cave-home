// SPDX-License-Identifier: Apache-2.0
//! How the page of a home is reached: encrypted or not, under which names, and
//! through which proxies.

use crate::deliveries::Deliveries;
use cave_home_tls::{Name, Network};
use parking_lot::RwLock;
use std::fmt;
use std::sync::Arc;
use tokio_rustls::TlsAcceptor;

/// The way in. The default takes plain requests under every name, and believes no
/// proxy.
#[derive(Clone, Default)]
pub struct Entrance {
    /// Takes encrypted connections, on the same port as the plain ones.
    pub encryption: Option<TlsAcceptor>,
    /// What becomes of a plain request.
    pub plain: Plain,
    /// The proxies that are believed when they say for whom they ask.
    pub proxies: Vec<Network>,
    /// Whether browsers are to remember that this home is there over HTTPS only
    /// (RFC 6797). `Some(false)` has them forget it, and `None` says nothing about it.
    ///
    /// They are told only over HTTPS, and only under the names in
    /// [`Known::vouched_for`] or through a proxy.
    pub remembers_https: Option<bool>,
    /// What the home is called.
    pub known: KnownNames,
    /// The authority of the home, for its page [`serving::TRUST`]. Without one there
    /// is no such page.
    ///
    /// [`serving::TRUST`]: cave_home_portal::serving::TRUST
    pub trust: Option<Arc<Trust>>,
    /// Where devices leave what they have to say.
    pub deliveries: Deliveries,
}

impl fmt::Debug for Entrance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entrance")
            .field("is_encrypted", &self.encryption.is_some())
            .field("plain", &self.plain)
            .field("proxies", &self.proxies)
            .finish_non_exhaustive()
    }
}

/// What becomes of a plain request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Plain {
    /// It is answered like an encrypted one.
    #[default]
    Answered,
    /// It is led to the encrypted page, if there is one. The page about the
    /// authority of the home is shown all the same: a phone needs it before.
    LedOn,
}

/// The authority of the home, as the page for the phones shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// It is there to stay.
    Kept {
        /// Its certificate, in DER.
        certificate: Vec<u8>,
        /// What a phone calls it.
        title: String,
        /// By which a person can tell that it is the right one, and the same as Windows
        /// has it.
        fingerprint: String,
        thumbprint: String,
    },
    /// The hub cannot use its files. What it has made in their place is gone after the
    /// next start, so nobody is to install it.
    Missing,
}

/// What the home is called, as far as it knows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Known {
    /// Its names and addresses. Those that nobody in the internet can have are fine
    /// without standing here.
    pub names: Vec<Name>,
    /// Whether these are all of them, so that nothing is shown under another one.
    pub are_all: bool,
    /// Its own address, with the port: `192.0.2.7:8123`.
    pub address: String,
    /// The names under which the page has a certificate that browsers know by
    /// themselves.
    pub vouched_for: Vec<Name>,
}

/// [`Known`], which can change while the Portal runs. Every clone is about the same
/// home.
#[derive(Debug, Clone, Default)]
pub struct KnownNames(Arc<RwLock<Known>>);

impl KnownNames {
    /// The home is called this from now on.
    pub fn are_now(&self, known: Known) {
        *self.0.write() = known;
    }

    pub(crate) fn get(&self) -> Known {
        self.0.read().clone()
    }
}
