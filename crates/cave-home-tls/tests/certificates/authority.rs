// SPDX-License-Identifier: Apache-2.0
//! The authority of a home: made once, kept, and good for nothing but a home.

use crate::support::{Home, Scratch, TestResult, names, today};
use cave_home_tls::{Authority, Trouble, fingerprint};
use rcgen::{
    BasicConstraints, CertificateParams, CustomExtension, DistinguishedName, DnType, IsCa, Issuer,
    KeyIdMethod, KeyPair, PublicKeyData, SanType,
};
use rustls::RootCertStore;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use x509_parser::oid_registry::OID_X509_EXT_NAME_CONSTRAINTS;
use x509_parser::prelude::{FromDer, ParsedExtension, X509Certificate};

#[test]
fn it_is_made_once_and_only_its_owner_can_read_it() -> TestResult {
    let folder = Scratch::new()?;
    assert!(Authority::load(folder.path())?.is_none());
    let made = Authority::load_or_create(folder.path(), &names(&["hub"])?)?;
    let again = Authority::load_or_create(folder.path(), &names(&["another"])?)?;
    let loaded = Authority::load(folder.path())?.ok_or("it is not there")?;
    for other in [&again, &loaded] {
        assert_eq!(other.der(), made.der());
        assert_eq!(other.title(), made.title());
        assert_eq!(other.path(), Some(&*folder.kept("authority.crt")));
    }
    let who_can = |name| std::fs::metadata(folder.kept(name)).map(|file| file.permissions().mode());
    assert_eq!(who_can("authority.key")? & 0o777, 0o600);
    assert_eq!(who_can("")? & 0o777, 0o700);
    // The text for devices is the same certificate.
    let text = made.pem();
    let read = CertificateDer::from_pem_slice(text.as_bytes())?;
    assert_eq!(&*read, made.der());
    assert_eq!(std::fs::read_to_string(folder.kept("authority.crt"))?, text);
    assert_eq!(
        [made.is_new(), again.is_new(), loaded.is_new()],
        [true, false, false]
    );
    assert_eq!(made.fingerprint(), fingerprint(made.der()));
    assert_eq!(made.fingerprint().len(), 32 * 3 - 1);
    // Windows shows only the shorter one, in small letters and without a space.
    let thumbprint = made.thumbprint();
    assert_eq!(thumbprint.len(), 20 * 2);
    assert!(
        thumbprint
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert!(!format!("{made:?}").contains("PRIVATE"));
    Ok(())
}

/// A start that was interrupted after the key, or somebody who has deleted the
/// wrong file.
#[test]
fn with_its_key_the_certificate_comes_back_as_the_same_authority() -> TestResult {
    let folder = Scratch::new()?;
    let before = Authority::load_or_create(folder.path(), &names(&["hub"])?)?;
    std::fs::remove_file(folder.kept("authority.crt"))?;
    let after = Authority::load_or_create(folder.path(), &names(&["hub"])?)?;
    assert_eq!(after.title(), before.title());
    // No phone has to be told.
    assert!(!after.is_new());
    let key = std::fs::read_to_string(folder.kept("authority.key"))?;
    let key = KeyPair::from_pem(&key)?.subject_public_key_info();
    let has_the_key = |der: &[u8]| der.windows(key.len()).any(|part| part == key);
    assert!(has_the_key(before.der()) && has_the_key(after.der()));
    Ok(())
}

/// The phones trust this one and no other, so it is not made anew behind the back of
/// the household.
#[test]
fn without_its_key_nothing_is_made_anew() -> TestResult {
    let folder = Scratch::new()?;
    let own = names(&["hub"])?;
    Authority::load_or_create(folder.path(), &own)?;
    let certificate = std::fs::read(folder.kept("authority.crt"))?;
    let key = std::fs::read(folder.kept("authority.key"))?;

    std::fs::remove_file(folder.kept("authority.key"))?;
    let gone = Authority::load_or_create(folder.path(), &own).err();
    let gone = gone.ok_or("it was made anew")?;
    assert!(matches!(gone, Trouble::KeyIsGone { .. }), "{gone}");
    // Nobody looks for it again before that.
    let what_now = "put a saved copy back and start your home again";
    assert!(gone.to_string().contains(what_now), "{gone}");
    assert!(!folder.kept("authority.key").exists());

    std::fs::write(folder.kept("authority.key"), "nothing")?;
    let damaged = Authority::load_or_create(folder.path(), &own).err();
    let damaged = damaged.ok_or("it was made anew")?;
    assert!(matches!(damaged, Trouble::NoKey(_)), "{damaged}");

    let other = KeyPair::generate()?.serialize_pem();
    std::fs::write(folder.kept("authority.key"), other)?;
    let other = Authority::load_or_create(folder.path(), &own).err();
    let other = other.ok_or("it was made anew")?;
    assert!(matches!(other, Trouble::Different { .. }), "{other}");

    assert_eq!(std::fs::read(folder.kept("authority.crt"))?, certificate);
    std::fs::write(folder.kept("authority.key"), key)?;
    Authority::load_or_create(folder.path(), &own)?;
    Ok(())
}

/// The home goes on meanwhile, with a certificate that no phone knows.
#[tokio::test]
async fn a_home_starts_without_its_key_and_says_so() -> TestResult {
    let folder = Scratch::new()?;
    let before = Home::start(&folder, None, &["hub.local"], today())?;
    std::fs::remove_file(folder.kept("authority.key"))?;
    let mut home = Home::start(&folder, None, &["hub.local"], today())?;
    let said = home.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("authority.key"), "{said:?}");
    home.open_own("hub.local").await?.works().await?;
    let trusted = before.certificates.authority().der();
    assert!(home.open(trusted, "hub.local").await.is_err());
    assert_eq!(home.certificates.authority().path(), None);
    Ok(())
}

/// Somebody has got hold of the key. What they sign for a page in the internet is
/// not taken by a phone that reads what the authority is for.
#[test]
fn it_cannot_speak_for_anybody_outside_a_home() -> TestResult {
    let folder = Scratch::new()?;
    let own = names(&["hub", "192.0.2.7", "192.168.1.20"])?;
    let authority = Authority::load_or_create(folder.path(), &own)?;
    let key = std::fs::read_to_string(folder.kept("authority.key"))?;
    let key = KeyPair::from_pem(&key)?;
    let der = CertificateDer::from(authority.der().to_vec());
    let issuer = Issuer::from_ca_cert_der(&der, key)?;

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(authority.der().to_vec()))?;
    let phone =
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), cave_home_tls::provider())
            .build()?;
    for (name, is_taken) in [
        ("hub", true),
        ("hub.local", true),
        ("hub.fritz.box", true),
        ("hub.home.arpa", true),
        ("192.0.2.7", true),
        ("192.168.200.3", true),
        ("10.1.2.3", true),
        ("172.31.0.1", true),
        ("fd00::7", true),
        ("::1", true),
        ("example.com", false),
        ("hub.example.com", false),
        ("fritz.box.example.com", false),
        ("myfritz.box", false),
        ("192.0.2.8", false),
        ("172.32.0.1", false),
        ("2001:db8::7", false),
    ] {
        let leaf_key = KeyPair::generate()?;
        let mut leaf = CertificateParams::default();
        leaf.subject_alt_names = vec![match name.parse() {
            Ok(address) => SanType::IpAddress(address),
            Err(_) => SanType::DnsName(name.try_into()?),
        }];
        let leaf = leaf.signed_by(&leaf_key, &issuer)?;
        let now = today().duration_since(std::time::UNIX_EPOCH)?;
        let taken = phone.verify_server_cert(
            leaf.der(),
            &[],
            &ServerName::try_from(name)?,
            &[],
            UnixTime::since_unix_epoch(now),
        );
        assert_eq!(taken.is_ok(), is_taken, "{name}: {taken:?}");
    }
    Ok(())
}

#[test]
fn it_is_for_pages_and_devices_that_answer() -> TestResult {
    let folder = Scratch::new()?;
    let authority = Authority::load_or_create(folder.path(), &names(&["hub"])?)?;
    let (_, read) = X509Certificate::from_der(authority.der())?;
    let purposes = read.extended_key_usage()?.ok_or("it does not say")?.value;
    assert!(purposes.server_auth);
    let others = [
        purposes.any,
        purposes.client_auth,
        purposes.code_signing,
        purposes.email_protection,
        purposes.time_stamping,
        purposes.ocsp_signing,
    ];
    assert_eq!(others, [false; 6]);
    assert_eq!(purposes.other, []);
    Ok(())
}

/// Phones keep the certificate of an authority for thirty years, and the program that
/// has made it is another one after every update. What it signs has to fit to the file,
/// and not to what the program would write today.
#[tokio::test]
async fn one_of_another_version_signs_what_its_phones_take() -> TestResult {
    let (folder, now) = (Scratch::new()?, Scratch::new()?);
    let today = Authority::load_or_create(now.path(), &names(&["hub.local"])?)?;
    let (_, today) = X509Certificate::from_der(today.der())?;
    let limits = today
        .iter_extensions()
        .find(|one| one.oid == OID_X509_EXT_NAME_CONSTRAINTS);
    let limits = limits.ok_or("no limits")?.value.to_vec();

    let key = KeyPair::generate()?;
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    params
        .distinguished_name
        .push(DnType::OrganizationName, "A home of long ago");
    params
        .distinguished_name
        .push(DnType::CommonName, "Some other title");
    params.key_identifier_method = KeyIdMethod::PreSpecified(vec![7; 11]);
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.custom_extensions = vec![CustomExtension::from_oid_content(&[2, 5, 29, 30], limits)];
    std::fs::create_dir(folder.kept(""))?;
    std::fs::write(
        folder.kept("authority.crt"),
        params.self_signed(&key)?.pem(),
    )?;
    std::fs::write(folder.kept("authority.key"), key.serialize_pem())?;

    let home = Home::start(&folder, None, &["hub.local"], std::time::SystemTime::now())?;
    assert_eq!(home.certificates.authority().title(), "Some other title");
    let shown = home.open_own("hub.local").await?.shown()?;
    let (_, shown) = X509Certificate::from_der(&shown)?;
    let authority = home.certificates.authority().der().to_vec();
    let (_, authority) = X509Certificate::from_der(&authority)?;
    assert_eq!(shown.issuer().as_raw(), authority.subject().as_raw());
    let of_the_issuer = shown
        .iter_extensions()
        .find_map(|one| match one.parsed_extension() {
            ParsedExtension::AuthorityKeyIdentifier(id) => id.key_identifier.as_ref(),
            _ => None,
        });
    assert_eq!(of_the_issuer.ok_or("it does not say")?.0, [7; 11]);
    Ok(())
}
