// SPDX-License-Identifier: Apache-2.0
//! Whether a device is what it says it is, as far as that can be told without
//! asking anybody on the internet. The certificates are the public test ones of
//! connectedhomeip; a device of our own is made where its key is needed.

use crate::factory::Product;
use crate::{TestResult, vector};
use cave_home_matter::attestation::{Declaration, Maker, NotGenuine, Proof, Trusted, WhoSigned};
use cave_home_matter::x509::X509;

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
    assert_eq!(
        (middle.maker(), middle.product()),
        (Some(0xFFF1), Some(0x8000))
    );
    assert_eq!(
        (device.maker(), device.product()),
        (Some(0xFFF1), Some(0x8000))
    );
    assert!(root.is_authority() && middle.is_authority() && !device.is_authority());
    let mut bytes = vector(PUBLISHED, "DAC-FFF1-8000-0000")?;
    bytes.push(0);
    assert!(
        X509::from_der(&bytes).is_err(),
        "there is something behind it"
    );
    bytes.truncate(100);
    assert!(X509::from_der(&bytes).is_err());
    Ok(())
}

/// `sTestCMS_CertElements01` and `02`, `TestCertificationDeclaration.cpp`.
#[test]
fn a_declaration_says_which_products_are_certified() -> TestResult {
    let one = Declaration::from_der(&vector(PUBLISHED, "SignedMessage01")?)?;
    assert_eq!(
        (one.maker, one.products.as_slice()),
        (0xFFF1, &[0x8000][..])
    );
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

/// What `product` answers in a conversation of its own.
fn proof(product: &Product) -> TestResult<Proof> {
    let (nonce, challenge) = ([5; 32], [9; 16]);
    let (elements, signature) = product.answer(&nonce, &challenge)?;
    Ok(Proof {
        elements,
        signature: signature.to_vec(),
        challenge,
        nonce,
        device: product.device.clone(),
        middle: product.middle.clone(),
        maker: product.maker,
        product: product.model,
    })
}

#[test]
fn a_device_of_a_maker_somebody_vouches_for_is_known() -> TestResult {
    let product = Product::new(0x1234, 0x8000)?;
    let (authority, signer) = (
        X509::from_der(&product.authority)?,
        X509::from_der(&product.signer)?,
    );
    let found = proof(&product)?.check(&Trusted::new([authority.clone()]))?;
    assert_eq!(found.maker, Maker::Known);
    assert_eq!(found.declaration, WhoSigned::Nobody);
    let found = proof(&product)?.check(&Trusted::new([authority, signer]))?;
    assert_eq!(found.declaration, WhoSigned::Known);
    Ok(())
}

#[test]
fn a_device_nobody_vouches_for_is_said_to_be_unknown() -> TestResult {
    let product = Product::new(0x1234, 0x8000)?;
    let found = proof(&product)?.check(&Trusted::default())?;
    assert_eq!(found.maker, Maker::Unknown);
    // Another authority that calls itself the same has another key.
    let other = Product::new(0x1234, 0x8000)?;
    let trusted = Trusted::new([X509::from_der(&other.authority)?]);
    assert_eq!(proof(&product)?.check(&trusted)?.maker, Maker::Unknown);
    let test = Product::new(0xFFF1, 0x8000)?;
    assert_eq!(proof(&test)?.check(&trusted)?.maker, Maker::Test);
    Ok(())
}

#[test]
fn the_certificates_of_a_folder_are_trusted() -> TestResult {
    let folder = std::env::temp_dir().join(format!("cave-home-matter-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let product = Product::new(0x1234, 0x8000)?;
    std::fs::write(folder.join("maker.der"), &product.authority)?;
    std::fs::write(folder.join("broken.der"), b"nothing")?;
    std::fs::write(folder.join("notes.txt"), b"nothing")?;
    let pem = "text before\n-----BEGIN CERTIFICATE-----\nMIIBvTCCAWSgAwIBAgIITqjoMYLUHBwwCgYIKoZIzj0EAwIwMDEYMBYGA1UEAwwP\nTWF0dGVyIFRlc3QgUEFBMRQwEgYKKwYBBAGConwCAQwERkZGMTAgFw0yMTA2Mjgx\nNDIzNDNaGA85OTk5MTIzMTIzNTk1OVowMDEYMBYGA1UEAwwPTWF0dGVyIFRlc3Qg\nUEFBMRQwEgYKKwYBBAGConwCAQwERkZGMTBZMBMGByqGSM49AgEGCCqGSM49AwEH\nA0IABLbLY3KIfyko9brIGqnZOuJDHK2p154kL2UXfvnO2TKijs0Duq9qj8oYShpQ\nNUKWDUU/MD8fGUIddR6Pjxqam3WjZjBkMBIGA1UdEwEB/wQIMAYBAf8CAQEwDgYD\nVR0PAQH/BAQDAgEGMB0GA1UdDgQWBBRq/SJ3H1Ef7L8WQZdnENzcMaFxfjAfBgNV\nHSMEGDAWgBRq/SJ3H1Ef7L8WQZdnENzcMaFxfjAKBggqhkjOPQQDAgNHADBEAiBQ\nqoAC9NkyqaAFOPZTaK0P/8jvu8m+t9pWmDXPmqdRDgIgI7rI/g8j51RFtlM5CBpH\nmUkpxyqvChVI1A0DTVFLJd4=\n-----END CERTIFICATE-----\n";
    std::fs::write(folder.join("test.pem"), pem)?;
    let trusted = Trusted::from_folder(&folder);
    let nothing = Trusted::from_folder(&folder.join("missing"));
    std::fs::remove_dir_all(&folder)?;
    let trusted = trusted?;
    assert_eq!(proof(&product)?.check(&trusted)?.maker, Maker::Known);
    assert_eq!(proof(&product)?.check(&nothing?)?.maker, Maker::Unknown);
    let published = X509::from_der(&vector(PUBLISHED, "PAA-FFF1")?)?;
    assert!(
        trusted.has(&published),
        "the one with letters is read as well"
    );
    Ok(())
}

#[test]
fn a_device_that_contradicts_itself_is_refused() -> TestResult {
    let product = Product::new(0x1234, 0x8000)?;
    let trusted = Trusted::default();
    let check = |change: &dyn Fn(&mut Proof)| -> TestResult<Result<(), NotGenuine>> {
        let mut proof = proof(&product)?;
        change(&mut proof);
        Ok(proof.check(&trusted).map(|_| ()))
    };
    assert_eq!(check(&|_| {})?, Ok(()));
    // An answer to another question, or in another conversation.
    assert_eq!(
        check(&|proof| proof.nonce = [6; 32])?,
        Err(NotGenuine::OldAnswer)
    );
    assert_eq!(
        check(&|proof| proof.challenge = [0; 16])?,
        Err(NotGenuine::Signature)
    );
    assert_eq!(
        check(&|proof| proof.signature = vec![1; 64])?,
        Err(NotGenuine::Signature)
    );
    // It says that it is another product.
    assert_eq!(
        check(&|proof| proof.product = 0x8001)?,
        Err(NotGenuine::OtherProduct)
    );
    assert_eq!(
        check(&|proof| proof.maker = 0x1235)?,
        Err(NotGenuine::OtherProduct)
    );
    // The certificates do not belong together.
    let other = Product::new(0x1234, 0x8000)?;
    assert_eq!(
        check(&|proof| proof.middle.clone_from(&other.middle))?,
        Err(NotGenuine::Certificates)
    );
    // The certificate of the maker says another product than the device.
    let other = Product::with_middle(0x1234, 0x8000, Some(0x8001), (true, false))?;
    assert_eq!(
        proof(&other)?.check(&trusted),
        Err(NotGenuine::OtherProduct)
    );
    assert_eq!(
        check(&|proof| proof.device.truncate(9))?,
        Err(NotGenuine::Certificates)
    );
    assert_eq!(
        check(&|proof| proof.elements.truncate(9))?,
        Err(NotGenuine::Signature)
    );
    Ok(())
}

/// The declaration, the certificate and the device itself each say what it is.
#[test]
fn the_papers_of_another_product_are_refused() -> TestResult {
    let one = Product::new(0x1234, 0x8000)?;
    let other = Product::new(0x1234, 0x8001)?;
    let check = |product: &Product| -> TestResult<Result<(), NotGenuine>> {
        Ok(proof(product)?.check(&Trusted::default()).map(|_| ()))
    };
    let mut other_declaration = Product::new(0x1234, 0x8000)?;
    other_declaration.declaration.clone_from(&other.declaration);
    assert_eq!(check(&other_declaration)?, Err(NotGenuine::OtherProduct));
    let mut other_certificate = other;
    other_certificate.model = 0x8000;
    other_certificate.declaration.clone_from(&one.declaration);
    assert_eq!(check(&other_certificate)?, Err(NotGenuine::OtherProduct));
    assert_eq!(check(&one)?, Ok(()));
    Ok(())
}

#[test]
fn a_maker_that_may_not_sign_makes_no_devices() -> TestResult {
    // And a device that may is none.
    for may_sign in [(false, false), (true, true)] {
        let product = Product::with_middle(0x1234, 0x8000, None, may_sign)?;
        assert_eq!(
            proof(&product)?.check(&Trusted::default()),
            Err(NotGenuine::Certificates)
        );
    }
    Ok(())
}

/// A certificate says in two places how it is signed.
#[test]
fn a_certificate_that_is_signed_in_two_ways_is_none() -> TestResult {
    let bytes = vector(PUBLISHED, "PAA-FFF1")?;
    let way = [0x2A, 0x86, 0x48, 0xCE, 0x3D, 4, 3, 2];
    let is_way = |at: &usize| bytes.get(*at..at + way.len()) == Some(&way);
    let places: Vec<_> = (0..bytes.len()).filter(is_way).collect();
    assert_eq!(places.len(), 2);
    for at in places {
        let mut changed = bytes.clone();
        changed[at + way.len() - 1] = 3;
        assert!(X509::from_der(&changed).is_err());
    }
    Ok(())
}

/// The certificate of an authority can say that it is only for one maker
/// (6.2.3.1).
#[test]
fn an_authority_for_one_maker_vouches_for_no_other() -> TestResult {
    for (maker, found) in [(0x1234, Maker::Known), (0x1235, Maker::Unknown)] {
        let product = Product::made((0x1234, 0x8000), Some(maker), None, (true, false))?;
        let trusted = Trusted::new([X509::from_der(&product.authority)?]);
        assert_eq!(proof(&product)?.check(&trusted)?.maker, found);
    }
    Ok(())
}
