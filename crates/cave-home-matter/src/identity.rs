// SPDX-License-Identifier: Apache-2.0
//! The numbers a home and its members are known by.
//!
//! What Matter calls a fabric is a home here: the devices whose certificates
//! come from one root key.

use crate::crypto::{Key, PublicKey, derive};
use crate::error::MatterError;
use crate::mac::hmac_sha256;
use hmac::Mac;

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
