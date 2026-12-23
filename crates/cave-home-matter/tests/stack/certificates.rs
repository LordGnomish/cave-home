// SPDX-License-Identifier: Apache-2.0
//! The certificates that make a device a member of a home:
//! `src/credentials/tests/CHIPCert_test_vectors.cpp` of connectedhomeip.

use crate::{TestResult, hex, vector};
use cave_home_matter::cert::{Certificate, Extension, check_chain, request_key};
use cave_home_matter::crypto::KeyPair;
use cave_home_matter::tlv::{Tag, Value};

const PUBLISHED: &str = include_str!("../vectors/certificates.txt");

fn published(name: &str) -> TestResult<Certificate> {
    let bytes = vector(PUBLISHED, &format!("{name}_Chip"))?;
    Ok(Certificate::from_bytes(&bytes)?)
}

#[test]
fn a_certificate_is_read_and_written_as_it_is() -> TestResult {
    for name in [
        "Root01",
        "ICA01",
        "Node01_01",
        "Root02",
        "ICA02",
        "Node02_01",
        "Node02_02",
        "Node02_05",
    ] {
        let bytes = vector(PUBLISHED, &format!("{name}_Chip"))?;
        assert_eq!(published(name)?.to_bytes(), bytes, "{name}");
    }
    Ok(())
}

/// What is signed is the certificate in the form of the world outside.
#[test]
fn the_other_form_of_a_certificate_is_the_published_one() -> TestResult {
    for name in [
        "Root01",
        "ICA01",
        "Node01_01",
        "Root02",
        "ICA02",
        "Node02_01",
        "Node02_02",
        "Node02_05",
    ] {
        let x509 = vector(PUBLISHED, &format!("{name}_DER"))?;
        assert_eq!(
            hex::encode(published(name)?.to_x509()?),
            hex::encode(x509),
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn a_chain_says_who_the_device_is() -> TestResult {
    let member = check_chain(
        &published("Node01_01")?,
        Some(&published("ICA01")?),
        &published("Root01")?,
    )?;
    assert_eq!(member.node, 0xDEDE_DEDE_0001_0001);
    assert_eq!(member.fabric, 0xFAB0_0000_0000_001D);
    let tagged = check_chain(
        &published("Node02_05")?,
        Some(&published("ICA02")?),
        &published("Root02")?,
    )?;
    assert_ne!(tagged.tags, Vec::<u32>::new());
    Ok(())
}

#[test]
fn a_chain_with_a_wrong_link_is_refused() -> TestResult {
    let (node, middle, root) = (
        published("Node01_01")?,
        published("ICA01")?,
        published("Root01")?,
    );
    // The middle is missing, belongs to another home, or is not one.
    assert!(check_chain(&node, None, &root).is_err());
    assert!(check_chain(&node, Some(&published("ICA02")?), &root).is_err());
    assert!(check_chain(&node, Some(&middle), &published("Root02")?).is_err());
    assert!(check_chain(&node, Some(&node), &root).is_err());
    let mut other_root = root.clone();
    other_root.not_after += 1;
    assert!(check_chain(&node, Some(&middle), &other_root).is_err());
    // An authority is no device, and a device no authority.
    assert!(check_chain(&middle, None, &root).is_err());
    assert!(check_chain(&node, Some(&middle), &middle).is_err());
    // Something in it was changed after it was signed.
    let mut changed = node;
    changed.not_after += 1;
    assert!(check_chain(&changed, Some(&middle), &root).is_err());
    Ok(())
}

#[test]
fn a_home_makes_its_own_members() -> TestResult {
    let (home, device) = (KeyPair::generate(), KeyPair::generate());
    let root = Certificate::of_home(&home, 1)?;
    let node = Certificate::of_member(&home, &root, 0xFAB1, 0x1234, device.public())?;
    // It arrives in the same form.
    let root = Certificate::from_bytes(&root.to_bytes())?;
    let node = Certificate::from_bytes(&node.to_bytes())?;
    let member = check_chain(&node, None, &root)?;
    assert_eq!((member.fabric, member.node), (0xFAB1, 0x1234));
    assert_eq!(node.key(), device.public());
    // Another home has another root with the same name.
    let other = Certificate::of_home(&KeyPair::generate(), 1)?;
    assert!(check_chain(&node, None, &other).is_err());
    Ok(())
}

/// Two members never have the same number on their certificates, and a device
/// that knows no time takes them.
#[test]
fn a_certificate_has_a_number_of_its_own_and_no_end() -> TestResult {
    let home = KeyPair::generate();
    let root = Certificate::of_home(&home, 1)?;
    let make = || Certificate::of_member(&home, &root, 1, 2, home.public());
    let (one, other) = (make()?, make()?);
    assert_ne!(one.serial(), other.serial());
    assert_eq!(one.not_after, 0);
    assert!(root.extensions().contains(&Extension::KeyUsage(0x60)));
    assert!(one.extensions().contains(&Extension::KeyUsage(0x1)));
    // The devices of today have no room for more (6.1.3).
    assert!(one.to_bytes().len() <= 400);
    Ok(())
}

/// `kGoodCsr`, `src/crypto/tests/TestChipCryptoPAL.cpp`.
const REQUEST: &str = "3081ca3070020100300e310c300a060355040a0c034353523059301306072a8648ce\
    3d020106082a8648ce3d03010703420004a3bea1f54201073c4b7585d8e298ac2ff698dbd95be07ec104d573c5b090\
    7727001e22c7895e4d750789820f49b659d5c5157d93e6805c70890a43103deb3d4aa000300c06082a8648ce3d0403\
    020500034800304502201d8621b4c2e1a9f3bcc87cdab4b9c68cd0e49a9cef029398277e81215d209d320221008b6b\
    49b67d3e679eb122d36382404f49a4dc1735ac4b7abf52055868e0aad28e";

#[test]
fn a_device_asks_for_a_certificate_with_its_own_key() -> TestResult {
    let mut request = hex(REQUEST)?;
    let key = request_key(&request)?;
    assert!(hex::encode(key.as_bytes()).starts_with("04a3bea1f54201073c4b"));
    assert!(request_key(request.get(..100).unwrap_or_default()).is_err());
    // Whoever asks has the key: it has signed the request.
    if let Some(byte) = request.last_mut() {
        *byte ^= 1;
    }
    assert!(request_key(&request).is_err());
    Ok(())
}

/// A device can sign something, but no certificates.
#[test]
fn a_device_makes_no_members() -> TestResult {
    let (home, device) = (KeyPair::generate(), KeyPair::generate());
    let root = Certificate::of_home(&home, 1)?;
    let member = Certificate::of_member(&home, &root, 5, 2, device.public())?;
    let other = Certificate::of_member(&device, &member, 5, 3, home.public())?;
    assert!(check_chain(&other, Some(&member), &root).is_err());
    Ok(())
}

/// The form has room for other kinds of keys, which nobody has defined.
#[test]
fn another_kind_of_key_is_refused() -> TestResult {
    let bytes = Certificate::of_home(&KeyPair::generate(), 1)?.to_bytes();
    for kind in [2, 7, 8] {
        let Value::Struct(mut fields) = Value::from_bytes(&bytes)? else {
            return Err("it is no structure".into());
        };
        for (name, value) in &mut fields {
            if *name == Tag::Context(kind) {
                *value = Value::from(2_u8);
            }
        }
        let changed = Value::Struct(fields).to_bytes();
        assert!(Certificate::from_bytes(&changed).is_err(), "{kind}");
    }
    Ok(())
}
