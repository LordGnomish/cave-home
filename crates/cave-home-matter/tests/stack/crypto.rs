// SPDX-License-Identifier: Apache-2.0
//! The keys of a home and what is sealed with them.

use crate::{TestResult, hex};
use cave_home_matter::crypto::{KeyPair, PublicKey, open, seal};
use cave_home_matter::identity::{compressed_fabric_id, destination_id, group_key};

/// The root key and the fabric of the examples in the specification (4.3.2.2
/// and 4.14.2.4).
const ROOT: &str = "044a9f42b1ca4840d37292bbc7f6a7e11e22200c976fc900dbc98a7a383a641cb8\
                    254a2e56d4e295a847943b4e3897c4a773e930277b4d9fbede8a052686bfacfa";
const FABRIC: u64 = 0x2906_C908_D115_D362;

/// `TestCompressedFabricIdentifier`, `src/crypto/tests/TestChipCryptoPAL.cpp`.
#[test]
fn a_home_has_the_short_name_of_the_example() -> TestResult {
    let root = PublicKey::from_bytes(&hex(ROOT)?)?;
    let name = compressed_fabric_id(&root, FABRIC)?;
    assert_eq!(hex::encode(name), "87e1b004e235a130");
    Ok(())
}

/// `TestGroup_OperationalKeyDerivation`, in the same file.
#[test]
fn the_key_of_a_group_comes_from_its_epoch_key() -> TestResult {
    for (epoch, fabric, key) in [
        (
            "a0a1a2a3a4a5a6a7a8a9aaabacadaeaf",
            "2906c908d115d362",
            "1f19ed3cef8a211baf306faeeee7aac6",
        ),
        (
            "235bf7e62823d358dca4ba50b1535f4b",
            "87e1b004e235a130",
            "a6f5306baf6d050af23ba4bd6b9dd960",
        ),
    ] {
        let epoch: [u8; 16] = hex(epoch)?.as_slice().try_into()?;
        let fabric: [u8; 8] = hex(fabric)?.as_slice().try_into()?;
        assert_eq!(hex::encode(group_key(&epoch, &fabric)?), key);
    }
    Ok(())
}

/// `DestinationIdTest`, `src/protocols/secure_channel/tests/TestCASESession.cpp`.
#[test]
fn a_device_is_called_by_the_name_of_the_example() -> TestResult {
    let root = PublicKey::from_bytes(&hex(ROOT)?)?;
    let key = hex("9bc61cd9c62a2df6d64dfcaa9dc472d4")?
        .as_slice()
        .try_into()?;
    let random = hex("7e171231568dfa17206b3accf8faec2f4d21b580113196f47c7c4deb810a73dc")?;
    let random = random.as_slice().try_into()?;
    let node = 0xCD55_44AA_7B13_EF14;
    assert_eq!(
        hex::encode(destination_id(&key, &random, &root, FABRIC, node)),
        "dc35dd5fc9134cc5544538c9c3fc4297c1ec3370c839136a80e10796451d4c53"
    );
    Ok(())
}

/// `test_vector_2ef53070ae20`, `src/crypto/tests/AES_CCM_128_test_vectors.h`.
#[test]
fn what_is_sealed_is_opened_with_the_same_key_only() -> TestResult {
    let key: [u8; 16] = hex("0953fa93e7caac9638f58820220a398e")?
        .as_slice()
        .try_into()?;
    let nonce: [u8; 13] = hex("00800000011201000012345678")?.as_slice().try_into()?;
    let plain = hex("fffd034b50057e400000010000")?;
    let sealed = seal(&key, &nonce, &[], &plain)?;
    assert_eq!(
        hex::encode(&sealed),
        "b5e5bfdacbaf6cb7fb6bff871fb0d6dd827d35bf372fa6425dcd17d356"
    );
    assert_eq!(open(&key, &nonce, &[], &sealed)?, plain);
    let mut other = sealed.clone();
    if let Some(first) = other.first_mut() {
        *first ^= 1;
    }
    assert!(open(&key, &nonce, &[], &other).is_err());
    assert!(open(&key, &nonce, &[1], &sealed).is_err());
    assert!(open(&[0; 16], &nonce, &[], &sealed).is_err());
    assert!(open(&key, &nonce, &[], &sealed[..15]).is_err());
    Ok(())
}

#[test]
fn a_signature_is_that_of_one_key_and_one_text() -> TestResult {
    let (one, other) = (KeyPair::generate(), KeyPair::generate());
    let signature = one.sign(b"text")?;
    one.public().verify(b"text", &signature)?;
    assert!(one.public().verify(b"tex", &signature).is_err());
    assert!(other.public().verify(b"text", &signature).is_err());
    assert!(one.public().verify(b"text", &[0; 64]).is_err());
    assert!(one.public().verify(b"text", &signature[..63]).is_err());
    assert_eq!(one.agree(other.public())?, other.agree(one.public())?);
    let again = KeyPair::from_secret(&one.secret())?;
    assert_eq!(again.public(), one.public());
    Ok(())
}

#[test]
fn what_is_no_point_of_the_curve_is_no_key() -> TestResult {
    let mut root = hex(ROOT)?;
    assert!(PublicKey::from_bytes(&root[1..]).is_err());
    if let Some(last) = root.last_mut() {
        *last ^= 1;
    }
    assert!(PublicKey::from_bytes(&root).is_err());
    assert!(PublicKey::from_bytes(&[0]).is_err());
    assert!(KeyPair::from_secret(&[0; 32]).is_err());
    Ok(())
}
