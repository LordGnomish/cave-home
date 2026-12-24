// SPDX-License-Identifier: Apache-2.0
//! The authority of a home, which its phones can trust.
//!
//! It is made once and stays the same for as long as the home does. Its key is what
//! counts: the certificate can be made from it again, and is the same for a phone.

use crate::constraints::{Constraints, OID};
use crate::files::{self, FOLDER};
use crate::fingerprint;
use crate::name::Name;
use crate::pair::Pair;
use crate::trouble::Trouble;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CustomExtension, DnType,
    ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose, PublicKeyData, SanType,
    SerialNumber, date_time_ymd,
};
use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use std::fmt;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;
use x509_parser::prelude::{FromDer, X509Certificate};

const CERTIFICATE: &str = "authority.crt";
const KEY: &str = "authority.key";

/// The years it is good for. They do not depend on the date of the hub: that can be
/// a wrong one at the first start, when it has not asked in the network yet.
const YEARS: [i32; 2] = [2026, 2056];

/// The authority of a home.
pub struct Authority {
    /// It is taken from the certificate, whatever version of the program has made that:
    /// what it signs has to fit to the file that the phones have.
    issuer: Issuer<'static, KeyPair>,
    /// What it is called there.
    title: String,
    certificate: CertificateDer<'static>,
    constraints: Constraints,
    /// The file of the certificate, `None` for one that is only for this run.
    path: Option<PathBuf>,
    is_new: bool,
}

/// Shows nothing of the key.
impl fmt::Debug for Authority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Authority")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Authority {
    /// The one in `data_dir`, or a new one if there is none, for a home that is
    /// called `names`.
    ///
    /// # Errors
    /// The files cannot be used or created. One that is there has not been changed.
    pub fn load_or_create(data_dir: &Path, names: &[Name]) -> Result<Self, Trouble> {
        let folder = data_dir.join(FOLDER);
        if let Some(authority) = Self::load(data_dir)? {
            return Ok(authority);
        }
        let key_path = folder.join(KEY);
        let kept = files::read_if_there(&key_path)?;
        // For a phone it is the same one as long as the key is.
        let is_new = kept.is_none();
        let key = if let Some(text) = kept {
            key_of(&text, &key_path)?
        } else {
            let key = KeyPair::generate()?;
            // The certificate comes second: with one there has been a key.
            files::keep(&folder, KEY, &key.serialize_pem())?;
            key
        };
        let mut authority = Self::with(key, names)?;
        files::keep(&folder, CERTIFICATE, &authority.pem())?;
        authority.is_new = is_new;
        authority.path = Some(folder.join(CERTIFICATE));
        Ok(authority)
    }

    /// The one in `data_dir`, `None` if the home has not made one yet.
    ///
    /// # Errors
    /// Its files cannot be used.
    pub fn load(data_dir: &Path) -> Result<Option<Self>, Trouble> {
        let folder = data_dir.join(FOLDER);
        let (path, key_path) = (folder.join(CERTIFICATE), folder.join(KEY));
        let Some(text) = files::read_if_there(&path)? else {
            return Ok(None);
        };
        let Some(key) = files::read_if_there(&key_path)? else {
            return Err(Trouble::KeyIsGone {
                certificate: path,
                key: key_path,
            });
        };
        let key = key_of(&key, &key_path)?;
        let Ok(certificate) = CertificateDer::from_pem_slice(&text) else {
            return Err(Trouble::NoCertificate(path));
        };
        let unusable = |error: String| Trouble::Unusable(path.clone(), error);
        let (_, read) =
            X509Certificate::from_der(&certificate).map_err(|error| unusable(error.to_string()))?;
        if read.public_key().raw != key.subject_public_key_info() {
            return Err(Trouble::Different {
                certificate: path,
                key: key_path,
            });
        }
        let constraints = Constraints::in_certificate(&read)
            .ok_or_else(|| unusable("it is not the one your home has made".to_owned()))?;
        let mut authority = Self::of(certificate, key, constraints)?;
        authority.path = Some(path);
        Ok(Some(authority))
    }

    /// One that is not kept, for a home called `names` that cannot use its own.
    pub(crate) fn for_now(names: &[Name]) -> Result<Self, Trouble> {
        Self::with(KeyPair::generate()?, names)
    }

    fn with(key: KeyPair, names: &[Name]) -> Result<Self, Trouble> {
        let constraints = Constraints::of_a_home(names);
        let mut params = params_of(&key);
        let extension = CustomExtension::from_oid_content(&OID, constraints.to_der());
        params.custom_extensions = vec![extension];
        let certificate = params.self_signed(&key)?.der().clone();
        Self::of(certificate, key, constraints)
    }

    fn of(
        certificate: CertificateDer<'static>,
        key: KeyPair,
        constraints: Constraints,
    ) -> Result<Self, Trouble> {
        let title = {
            let read = X509Certificate::from_der(&certificate);
            let (_, read) = read.map_err(|error| Trouble::NotMade(error.to_string()))?;
            let mut names = read.subject().iter_common_name();
            names
                .next()
                .and_then(|name| name.as_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        Ok(Self {
            issuer: Issuer::from_ca_cert_der(&certificate, key)?,
            title,
            certificate,
            constraints,
            path: None,
            is_new: false,
        })
    }

    /// Whether this home can be called `name` in a certificate of this authority.
    pub(crate) fn permits(&self, name: &Name) -> bool {
        self.constraints.permit(name)
    }

    /// A certificate for `names` and the owner of `key`.
    pub(crate) fn sign(
        &self,
        key: &KeyPair,
        names: &[Name],
        [begins, ends]: [OffsetDateTime; 2],
    ) -> Result<Certificate, Trouble> {
        let mut params = CertificateParams::default();
        let names = names.iter().map(|name| {
            Ok(match name {
                Name::Word(name) => SanType::DnsName(name.as_str().try_into()?),
                Name::Address(address) => SanType::IpAddress(*address),
            })
        });
        params.subject_alt_names = names.collect::<Result<_, rcgen::Error>>()?;
        params.distinguished_name.remove(DnType::CommonName);
        params
            .distinguished_name
            .push(DnType::CommonName, "cave-home");
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        params.not_before = begins;
        params.not_after = ends;
        params.serial_number = Some(new_serial_number()?);
        Ok(params.signed_by(key, &self.issuer)?)
    }

    /// The certificate for the phones, in DER. It is no secret.
    #[must_use]
    pub fn der(&self) -> &[u8] {
        &self.certificate
    }

    /// The same as text, for devices.
    #[must_use]
    pub fn pem(&self) -> String {
        const PER_LINE: usize = 64;
        let mut text = String::from("-----BEGIN CERTIFICATE-----\n");
        for line in base64(&self.certificate).as_bytes().chunks(PER_LINE) {
            text.extend(line.iter().copied().map(char::from));
            text.push('\n');
        }
        text.push_str("-----END CERTIFICATE-----\n");
        text
    }

    /// What it is called in the list of a phone.
    #[must_use]
    pub fn title(&self) -> String {
        self.title.clone()
    }

    /// Whether this start has made it. No phone trusts it then.
    #[must_use]
    pub const fn is_new(&self) -> bool {
        self.is_new
    }

    /// Whether it has signed `pair`, as far as that one says.
    pub(crate) fn has_signed(&self, pair: &Pair) -> bool {
        let read = X509Certificate::from_der(&self.certificate);
        read.is_ok_and(|(_, own)| own.subject().as_raw() == pair.issuer())
    }

    /// By which a person can tell that it is the right one.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.certificate)
    }

    /// The same as Windows shows it, which has only the SHA-1. That is enough to notice
    /// another file: nobody can make one that has the same.
    #[must_use]
    pub fn thumbprint(&self) -> String {
        let hash = digest(&SHA1_FOR_LEGACY_USE_ONLY, &self.certificate);
        let pairs = hash.as_ref().iter().map(|byte| format!("{byte:02x}"));
        pairs.collect::<Vec<_>>().concat()
    }

    /// Its file, if it is kept.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

/// What a certificate of the authority with this `key` says, but for what it may
/// speak for.
fn params_of(key: &KeyPair) -> CertificateParams {
    let mut params = CertificateParams::default();
    params.distinguished_name.remove(DnType::CommonName);
    params
        .distinguished_name
        .push(DnType::CommonName, title_of(key));
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    // Without this it would be one for everything a certificate can be for.
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let [begins, ends] = YEARS.map(|year| date_time_ymd(year, 1, 1));
    params.not_before = begins;
    params.not_after = ends;
    params
}

/// Two homes in the list of one phone have different names.
fn title_of(key: &KeyPair) -> String {
    let hash = digest(&SHA256, &key.subject_public_key_info());
    let [a, b, c, d] = [0, 1, 2, 3].map(|index| hash.as_ref()[index]);
    format!("cave-home {a:02X}{b:02X} {c:02X}{d:02X}")
}

/// The key in `text`, the content of the file at `path`.
pub fn key_of(text: &[u8], path: &Path) -> Result<KeyPair, Trouble> {
    let text = std::str::from_utf8(text).ok();
    let key = text.and_then(|text| KeyPair::from_pem(text).ok());
    key.ok_or_else(|| Trouble::NoKey(path.to_owned()))
}

/// A number that no other certificate has.
fn new_serial_number() -> Result<SerialNumber, Trouble> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Trouble::NotMade("no random numbers".to_owned()))?;
    // It has to be a positive one, and as long as it seems (RFC 5280, section
    // 4.1.2.2).
    bytes[0] = bytes[0] & 0x7f | 0x40;
    Ok(SerialNumber::from_slice(&bytes))
}

/// RFC 4648, section 4.
fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for part in bytes.chunks(3) {
        let byte = |index| u32::from(part.get(index).copied().unwrap_or_default());
        let number = byte(0) << 16 | byte(1) << 8 | byte(2);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            let letter = usize::try_from(number >> shift & 63).unwrap_or_default();
            let is_there = index <= part.len();
            text.push(if is_there {
                LETTERS[letter].into()
            } else {
                '='
            });
        }
    }
    text
}
