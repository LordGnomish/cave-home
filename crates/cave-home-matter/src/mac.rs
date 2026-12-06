// SPDX-License-Identifier: Apache-2.0
//! HMAC-SHA256 keyed without a fallible step.
//!
//! RFC 2104 defines HMAC for a key of any length, so keying one cannot fail.
//! The `hmac` crate's `new_from_slice` still returns a `Result`, because it
//! shares its signature with MACs that do reject key lengths, and every call
//! site had to discard an error that cannot occur. [`hmac_sha256`] takes the
//! other constructor, `Mac::new`, which is infallible and wants the key as one
//! block of the hash: it prepares that block the way RFC 2104 section 2 (and
//! `new_from_slice` itself) does. The MAC is still computed by the `hmac`
//! crate.

use hmac::digest::Key;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

/// HMAC over SHA-256.
pub type HmacSha256 = Hmac<Sha256>;

/// An HMAC-SHA256 instance keyed with `key`, whatever its length.
///
/// A key that fits the 64-byte block of SHA-256 is used as it is, padded with
/// zeros; a longer key is replaced by its SHA-256 digest first. The result is
/// the instance `HmacSha256::new_from_slice(key)` returns.
pub fn hmac_sha256(key: &[u8]) -> HmacSha256 {
    let mut block = Key::<HmacSha256>::default();
    if let Some(head) = block.get_mut(..key.len()) {
        head.copy_from_slice(key);
    } else {
        let digest = Sha256::digest(key);
        block[..digest.len()].copy_from_slice(&digest);
    }
    <HmacSha256 as Mac>::new(&block)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    /// The tag of `message` under an instance from `new_from_slice`.
    fn reference_tag(key: &[u8], message: &[u8]) -> TestResult<Vec<u8>> {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(key)?;
        mac.update(message);
        Ok(mac.finalize().into_bytes().to_vec())
    }

    fn tag(key: &[u8], message: &[u8]) -> Vec<u8> {
        let mut mac = hmac_sha256(key);
        mac.update(message);
        mac.finalize().into_bytes().to_vec()
    }

    /// Every key length from empty to well past two blocks, the block
    /// boundary included, gives the tag of the fallible constructor.
    #[test]
    fn equals_new_from_slice_for_every_key_length() -> TestResult {
        let material: Vec<u8> = (0..=u8::MAX).rev().collect();
        for len in 0..=material.len() {
            let key = &material[..len];
            assert_eq!(
                tag(key, b"message"),
                reference_tag(key, b"message")?,
                "key length {len}"
            );
        }
        Ok(())
    }

    /// RFC 4231 test cases 1 (20-byte key), 2 (4-byte key) and 6 (131-byte
    /// key, longer than the block).
    #[test]
    fn rfc_4231_vectors() {
        assert_eq!(
            hex::encode(tag(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex::encode(tag(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex::encode(tag(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn verifies_what_new_from_slice_produced() -> TestResult {
        let expected = reference_tag(b"key", b"message")?;
        let mut mac = hmac_sha256(b"key");
        mac.update(b"message");
        mac.verify_slice(&expected)?;
        Ok(())
    }
}
