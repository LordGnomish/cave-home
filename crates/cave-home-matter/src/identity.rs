// SPDX-License-Identifier: Apache-2.0
//! The numbers a home and its members are known by.
//!
//! What Matter calls a fabric is a home here: the devices whose certificates
//! come from one root key.

use crate::cert::{Certificate, Member, check_chain};
use crate::crypto::{Key, KeyPair, PublicKey, derive};
use crate::error::MatterError;
use crate::mac::hmac_sha256;
use hmac::Mac;
use std::fmt;

/// The name a home has in the network, which says nothing about it (4.3.2.2).
///
/// # Errors
/// None that can happen.
pub fn compressed_fabric_id(root: &PublicKey, fabric: u64) -> Result<[u8; 8], MatterError> {
    // The key without the byte that says in which form it is.
    let [_, key @ ..] = root.as_bytes();
    derive(key, &fabric.to_be_bytes(), b"CompressedFabric")
}

/// The key a group of members uses, from the one it was given (4.17.2).
///
/// # Errors
/// None that can happen.
pub fn group_key(epoch: &Key, compressed: &[u8; 8]) -> Result<Key, MatterError> {
    derive(epoch, compressed, b"GroupKey v1.0")
}

/// Whom somebody calls who says neither the home nor the member aloud
/// (4.14.2.4). `key` is that of the group of all members.
#[must_use]
pub fn destination_id(
    key: &Key,
    random: &[u8; 32],
    root: &PublicKey,
    fabric: u64,
    node: u64,
) -> [u8; 32] {
    let mut mac = hmac_sha256(key);
    mac.update(random);
    mac.update(root.as_bytes());
    mac.update(&fabric.to_le_bytes());
    mac.update(&node.to_le_bytes());
    mac.finalize().into_bytes().into()
}

/// What a member has that shows that it is one.
#[derive(Clone)]
pub struct Membership {
    pub(crate) root: Certificate,
    /// Its own certificate, as it was given to it.
    pub(crate) certificate: Vec<u8>,
    /// The one between the two, if there is one.
    pub(crate) middle: Option<Vec<u8>>,
    pub(crate) key: KeyPair,
    /// That of the group of all members.
    pub(crate) group: Key,
    own: Member,
}

/// It does not show its keys.
impl fmt::Debug for Membership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = f.debug_struct("Membership");
        shown.field("node", &self.own.node).finish_non_exhaustive()
    }
}

impl Membership {
    /// The membership of whoever has `key`, by the certificates as they travel
    /// and the key `epoch` that every member of the home is given.
    ///
    /// # Errors
    /// The certificates do not belong together, or to another key.
    pub fn new(
        root: &[u8],
        certificate: Vec<u8>,
        middle: Option<Vec<u8>>,
        key: KeyPair,
        epoch: &Key,
    ) -> Result<Self, MatterError> {
        let root = Certificate::from_bytes(root)?;
        let own = Certificate::from_bytes(&certificate)?;
        let between = middle.as_deref().map(Certificate::from_bytes).transpose()?;
        let member = check_chain(&own, between.as_ref(), &root)?;
        if own.key() != key.public() {
            return Err(MatterError::Crypto(
                "the certificate has another key".into(),
            ));
        }
        let name = compressed_fabric_id(root.key(), member.fabric)?;
        Ok(Self {
            group: group_key(epoch, &name)?,
            root,
            certificate,
            middle,
            key,
            own: member,
        })
    }

    #[must_use]
    pub const fn node(&self) -> u64 {
        self.own.node
    }

    #[must_use]
    pub const fn fabric(&self) -> u64 {
        self.own.fabric
    }

    /// The name of the home in the network.
    ///
    /// # Errors
    /// None that can happen.
    pub fn home_name(&self) -> Result<[u8; 8], MatterError> {
        compressed_fabric_id(self.root.key(), self.own.fabric)
    }
}
