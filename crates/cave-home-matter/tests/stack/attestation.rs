// SPDX-License-Identifier: Apache-2.0
//! Whether a device is what it says it is, as far as that can be told without
//! asking anybody on the internet. The certificates are the public test ones of
//! connectedhomeip; a device of our own is made where its key is needed.

use crate::{TestResult, vector};
use cave_home_matter::attestation::{Declaration, Maker, NotGenuine, Proof, Trusted, WhoSigned};
use cave_home_matter::crypto::KeyPair;
use cave_home_matter::tlv::Value;
use cave_home_matter::x509::{Profile, X509};

const PUBLISHED: &str = include_str!("../vectors/attestation.txt");

#[test]
fn the_published_chain_holds() -> TestResult {
    let read = |name| -> TestResult<X509> { Ok(X509::from_der(&vector(PUBLISHED, name)?)?) };
    let (root, middle, device) = (
        read("PAA-FFF1")?,
        read("PAI-FFF1-8000")?,
        read("DAC-FFF1-8000-0000")?,
    );
    root.is_signed_by(&root)?;
    middle.is_signed_by(&root)?;
    device.is_signed_by(&middle)?;
    assert!(device.is_signed_by(&root).is_err());
    assert!(middle.is_signed_by(&device).is_err());
    assert_eq!((root.maker(), root.product()), (Some(0xFFF1), None));
    assert_eq!((middle.maker(), middle.product()), (Some(0xFFF1), Some(0x8000)));
    assert_eq!((device.maker(), device.product()), (Some(0xFFF1), Some(0x8000)));
    assert!(root.is_authority() && middle.is_authority() && !device.is_authority());
    let mut bytes = vector(PUBLISHED, "DAC-FFF1-8000-0000")?;
    bytes.truncate(100);
    assert!(X509::from_der(&bytes).is_err());
    Ok(())
}

/// `sTestCMS_CertElements01` and `02`, `TestCertificationDeclaration.cpp`.
#[test]
fn a_declaration_says_which_products_are_certified() -> TestResult {
    let one = Declaration::from_der(&vector(PUBLISHED, "SignedMessage01")?)?;
    assert_eq!((one.maker, one.products.as_slice()), (0xFFF1, &[0x8000][..]));
    assert!(one.is_for(0xFFF1, 0x8000));
    assert!(!one.is_for(0xFFF1, 0x8001));
    assert!(!one.is_for(0xFFF2, 0x8000));
    assert!(one.is_only_a_test());
    let signer = X509::from_der(&vector(PUBLISHED, "SignerCert")?)?;
    one.is_signed_by(&signer)?;
    let two = Declaration::from_der(&vector(PUBLISHED, "SignedMessage02")?)?;
    two.is_signed_by(&signer)?;
    assert_eq!(two.products, [0x8001, 0x8002]);
    // Its device was made by somebody else.
    assert_eq!(two.device_from, Some((0xFFF1, 0x8000)));
    let other = X509::from_der(&vector(PUBLISHED, "PAA-FFF1")?)?;
    assert!(one.is_signed_by(&other).is_err());
    assert!(Declaration::from_der(&[0x30, 0]).is_err());
    Ok(())
}

/// A maker, one of its products, and what a hub has asked the product.
struct Product {
    root: X509,
    middle: X509,
    device: X509,
    key: KeyPair,
}

impl Product {
    fn new() -> TestResult<Self> {
        let (root_key, middle_key, key) =
            (KeyPair::generate(), KeyPair::generate(), KeyPair::generate());
        let root = X509::make(&Profile::root("Test Maker", 0xFFF1), &root_key, None)?;
        let middle = Profile::middle("Test Middle", 0xFFF1, root_key.public());
        let middle = X509::make_for(&middle, middle_key.public(), &root_key, &root)?;
        let device = Profile::device("Test Lamp", 0xFFF1, 0x8000, middle_key.public());
        let device = X509::make_for(&device, key.public(), &middle_key, &middle)?;
        Ok(Self { root, middle, device, key })
    }

    fn proof(&self, nonce: [u8; 32]) -> TestResult<Proof> {
        let elements = Value::structure([
            (1, Some(Value::Bytes(vector(PUBLISHED, "SignedMessage01")?))),
            (2, Some(Value::Bytes(nonce.to_vec()))),
            (3, Some(Value::from(0_u32))),
        ])
        .to_bytes();
        let challenge = [9; 16];
        let signature = self.key.sign(&[&elements[..], &challenge].concat())?.to_vec();
        Ok(Proof {
            elements,
            signature,
            challenge,
            nonce,
            device: self.device.to_der().to_vec(),
            middle: self.middle.to_der().to_vec(),
            maker: 0xFFF1,
            product: 0x8000,
        })
    }
}

#[test]
fn a_device_of_a_maker_somebody_vouches_for_is_known() -> TestResult {
    let product = Product::new()?;
    let trusted = Trusted::new([product.root.clone()]);
    let found = product.proof([5; 32])?.check(&trusted)?;
    assert_eq!(found.maker, Maker::Known);
    assert_eq!(found.declaration, WhoSigned::Nobody);
    let signer = X509::from_der(&vector(PUBLISHED, "SignerCert")?)?;
    let trusted = Trusted::new([product.root.clone(), signer]);
    assert_eq!(product.proof([5; 32])?.check(&trusted)?.declaration, WhoSigned::Known);
    Ok(())
}

#[test]
fn a_device_nobody_vouches_for_is_said_to_be_unknown() -> TestResult {
    let product = Product::new()?;
    let found = product.proof([5; 32])?.check(&Trusted::default())?;
    assert_eq!(found.maker, Maker::Unknown);
    // A certificate that only says it is the one of the maker.
    let other = Product::new()?;
    let trusted = Trusted::new([other.root]);
    assert_eq!(product.proof([5; 32])?.check(&trusted)?.maker, Maker::Unknown);
    Ok(())
}

#[test]
fn a_device_that_contradicts_itself_is_refused() -> TestResult {
    let product = Product::new()?;
    let trusted = Trusted::new([product.root.clone()]);
    let check = |change: &dyn Fn(&mut Proof)| -> TestResult<Result<(), NotGenuine>> {
        let mut proof = product.proof([5; 32])?;
        change(&mut proof);
        Ok(proof.check(&trusted).map(|_| ()))
    };
    assert_eq!(check(&|_| {})?, Ok(()));
    // An answer to another question, or in another conversation.
    assert_eq!(check(&|proof| proof.nonce = [6; 32])?, Err(NotGenuine::OldAnswer));
    assert_eq!(check(&|proof| proof.challenge = [0; 16])?, Err(NotGenuine::Signature));
    assert_eq!(check(&|proof| proof.signature = vec![1; 64])?, Err(NotGenuine::Signature));
    // It says that it is another product.
    assert_eq!(check(&|proof| proof.product = 0x8001)?, Err(NotGenuine::OtherProduct));
    assert_eq!(check(&|proof| proof.maker = 0xFFF2)?, Err(NotGenuine::OtherProduct));
    // The certificates do not belong together.
    let other = Product::new()?;
    let middle = other.middle.to_der().to_vec();
    assert_eq!(
        check(&|proof| proof.middle.clone_from(&middle))?,
        Err(NotGenuine::Certificates)
    );
    assert_eq!(check(&|proof| proof.device.truncate(9))?, Err(NotGenuine::Certificates));
    assert_eq!(check(&|proof| proof.elements.truncate(9))?, Err(NotGenuine::Signature));
    Ok(())
}
