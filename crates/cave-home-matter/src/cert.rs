// SPDX-License-Identifier: Apache-2.0
//! The certificates that make a device a member of a home (Matter core
//! specification, 6.4 and 6.5).
//!
//! They travel in a short form of their own ([`Certificate::to_bytes`]). What
//! is signed is the long form everybody else uses, X.509
//! ([`Certificate::to_x509`]), so both sides have to turn one into the other
//! in exactly the same way.

use crate::crypto::{KeyPair, PublicKey, SignatureBytes, random};
use crate::der::{self, Reader, item};
use crate::error::MatterError;
use crate::tlv::{Tag, Value};

/// 1 January 2021 in seconds since 2000, from when on the certificates of a
/// home are good. It lies before the first device was made, because a device
/// that does not know the time goes by the day its software was made (3.5.6.1).
const BEGINNING: u32 = 662_774_400;

/// Whom a name in a certificate means. The numbers are those of the short form
/// (6.5.6.1).
const NODE: u8 = 17;
const FABRIC: u8 = 21;
const ROOT: u8 = 20;
const MEMBER_TAG: u8 = 22;

/// What a key may be used for (6.5.11.2), and for what in TLS terms.
const SIGNS: u16 = 0x0001;
const SIGNS_CERTIFICATES: u16 = 0x0060;
const CLIENT: u8 = 2;
const SERVER: u8 = 1;

/// The object numbers of the attributes 1 to 16, behind `2.5.4.` for all but
/// the last one.
const COMMON: [u8; 15] = [3, 4, 5, 6, 7, 8, 10, 11, 12, 41, 42, 43, 44, 46, 65];
const DOMAIN_COMPONENT: &[u8] = &[0x09, 0x92, 0x26, 0x89, 0x93, 0xF2, 0x2C, 0x64, 0x01, 0x19];
/// `1.3.6.1.4.1.37244.1.`, before the number of a Matter attribute.
const MATTER: [u8; 9] = [0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0xA2, 0x7C, 0x01];
/// How a text is marked that has only simple letters.
const IS_PRINTABLE: u8 = 0x80;

fn wrong(what: &str) -> MatterError {
    MatterError::Crypto(format!("the certificate is not good: {what}"))
}

/// One part of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Number(u8, u64),
    Text(u8, String),
}

/// A name in a certificate, part by part.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Name(Vec<Part>);

/// What a certificate says besides whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Extension {
    /// Whether it may sign others, and how many may be between it and the last.
    Authority {
        is_one: bool,
        depth: Option<u8>,
    },
    KeyUsage(u16),
    Purposes(Vec<u8>),
    /// The short name of its key.
    SubjectKey(Vec<u8>),
    /// The short name of the key it is signed with.
    AuthorityKey(Vec<u8>),
    /// An extension in the long form that has no short one.
    Other(Vec<u8>),
}

/// A certificate of a home or of one of its members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    serial: Vec<u8>,
    issuer: Name,
    /// In seconds since 2000.
    pub not_before: u32,
    /// In seconds since 2000, 0 for never.
    pub not_after: u32,
    subject: Name,
    key: PublicKey,
    extensions: Vec<Extension>,
    signature: SignatureBytes,
}

/// Who a member of a home is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub node: u64,
    pub fabric: u64,
    /// Groups of controllers it belongs to.
    pub tags: Vec<u32>,
}

impl Name {
    fn number(&self, attribute: u8) -> Option<u64> {
        self.0.iter().find_map(|part| match part {
            Part::Number(kind, number) if *kind == attribute => Some(*number),
            _ => None,
        })
    }

    fn to_value(&self) -> Value {
        let parts = self.0.iter().map(|part| match part {
            Part::Number(kind, number) => (Tag::Context(*kind), Value::from(*number)),
            Part::Text(kind, text) => (Tag::Context(*kind), Value::from(text.as_str())),
        });
        Value::List(parts.collect())
    }

    fn from_value(value: &Value) -> Result<Self, MatterError> {
        let Value::List(parts) = value else {
            return Err(wrong("a name"));
        };
        let parts = parts.iter().map(|(tag, value)| match (tag, value) {
            (Tag::Context(kind @ 17..=22), value) => {
                let number = value.number().ok_or_else(|| wrong("a name"))?;
                Ok(Part::Number(*kind, number))
            }
            (Tag::Context(kind), Value::Text(text))
                if (1..=16).contains(&(kind & !IS_PRINTABLE)) =>
            {
                Ok(Part::Text(*kind, text.clone()))
            }
            _ => Err(wrong("a name")),
        });
        Ok(Self(parts.collect::<Result<_, _>>()?))
    }

    fn to_x509(&self) -> Vec<u8> {
        let parts: Vec<Vec<u8>> = self.0.iter().map(Part::to_x509).collect();
        let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        item(der::SEQUENCE, &parts)
    }
}

impl Part {
    fn to_x509(&self) -> Vec<u8> {
        let (object, kind, text) = match self {
            Self::Number(kind, number) => {
                let object = [&MATTER[..], &[kind - 16]].concat();
                let text = if *kind == MEMBER_TAG {
                    format!("{number:08X}")
                } else {
                    format!("{number:016X}")
                };
                (object, der::UTF8, text)
            }
            Self::Text(kind, text) => {
                let place = usize::from(kind & !IS_PRINTABLE).wrapping_sub(1);
                let object = COMMON.get(place).map_or_else(
                    || DOMAIN_COMPONENT.to_vec(),
                    |number| vec![0x55, 0x04, *number],
                );
                let is_simple = kind & IS_PRINTABLE != 0;
                let kind = if is_simple { der::PRINTABLE } else { der::UTF8 };
                (object, kind, text.clone())
            }
        };
        let object = item(der::OBJECT, &[&object]);
        let pair = item(der::SEQUENCE, &[&object, &item(kind, &[text.as_bytes()])]);
        item(der::SET, &[&pair])
    }
}

impl Extension {
    /// The bits of a key usage in the order of X.509, where the first is the
    /// highest, without the zeros at the end.
    fn usage_bits(usage: u16) -> Vec<u8> {
        let [low, high] = usage.to_le_bytes();
        let (low, high) = (low.reverse_bits(), high.reverse_bits());
        let bytes = if high == 0 {
            vec![low]
        } else {
            vec![low, high]
        };
        let last = if high == 0 { low } else { high };
        // At most seven bits of the last byte are not used.
        let unused = u8::try_from(last.trailing_zeros().min(7)).unwrap_or(0);
        item(der::BITS, &[&[unused], &bytes])
    }

    fn to_x509(&self) -> Vec<u8> {
        let (number, is_critical, content) = match self {
            Self::Authority { is_one, depth } => {
                let is_one = is_one.then(|| item(der::BOOLEAN, &[&[0xFF]]));
                let depth = depth.map(|depth| der::integer(&[depth]));
                let content = item(
                    der::SEQUENCE,
                    &[&is_one.unwrap_or_default(), &depth.unwrap_or_default()],
                );
                (19, true, content)
            }
            Self::KeyUsage(usage) => (15, true, Self::usage_bits(*usage)),
            Self::Purposes(purposes) => {
                // `1.3.6.1.5.5.7.3.` and the number of the purpose: the two
                // lists begin alike and part at the fifth.
                let purposes: Vec<Vec<u8>> = purposes
                    .iter()
                    .map(|purpose| {
                        let number = match purpose {
                            5 => 8,
                            6 => 9,
                            same => *same,
                        };
                        item(der::OBJECT, &[&[0x2B, 6, 1, 5, 5, 7, 3, number]])
                    })
                    .collect();
                let purposes: Vec<&[u8]> = purposes.iter().map(Vec::as_slice).collect();
                (37, true, item(der::SEQUENCE, &purposes))
            }
            Self::SubjectKey(name) => (14, false, item(der::BYTES, &[name])),
            Self::AuthorityKey(name) => (35, false, item(der::SEQUENCE, &[&item(0x80, &[name])])),
            Self::Other(whole) => return whole.clone(),
        };
        let object = item(der::OBJECT, &[&[0x55, 0x1D, number]]);
        let critical = is_critical.then(|| item(der::BOOLEAN, &[&[0xFF]]));
        let content = item(der::BYTES, &[&content]);
        item(
            der::SEQUENCE,
            &[&object, &critical.unwrap_or_default(), &content],
        )
    }

    fn to_value(&self) -> (Tag, Value) {
        let (tag, value) = match self {
            Self::Authority { is_one, depth } => (
                1,
                Value::structure([(1, Some(Value::Bool(*is_one))), (2, depth.map(Value::from))]),
            ),
            Self::KeyUsage(usage) => (2, Value::from(*usage)),
            Self::Purposes(purposes) => {
                let purposes = purposes.iter().map(|purpose| Value::from(*purpose));
                (3, Value::Array(purposes.collect()))
            }
            Self::SubjectKey(name) => (4, Value::Bytes(name.clone())),
            Self::AuthorityKey(name) => (5, Value::Bytes(name.clone())),
            Self::Other(whole) => (6, Value::Bytes(whole.clone())),
        };
        (Tag::Context(tag), value)
    }

    fn from_value((tag, value): &(Tag, Value)) -> Result<Self, MatterError> {
        let read = || {
            let bytes = || value.bytes().map(<[u8]>::to_vec);
            Some(match tag {
                Tag::Context(1) => Self::Authority {
                    is_one: value.get(1)?.truth()?,
                    depth: value.get(2).and_then(Value::number),
                },
                Tag::Context(2) => Self::KeyUsage(value.number()?),
                Tag::Context(3) => {
                    let purposes = value.items()?.iter().map(Value::number);
                    Self::Purposes(purposes.collect::<Option<_>>()?)
                }
                Tag::Context(4) => Self::SubjectKey(bytes()?),
                Tag::Context(5) => Self::AuthorityKey(bytes()?),
                Tag::Context(6) => Self::Other(bytes()?),
                _ => return None,
            })
        };
        read().ok_or_else(|| wrong("an extension"))
    }
}

impl Certificate {
    /// The certificate of a home: `home` says of itself that it is one.
    ///
    /// # Errors
    /// It cannot be signed.
    pub fn of_home(home: &KeyPair, number: u64) -> Result<Self, MatterError> {
        let name = Name(vec![Part::Number(ROOT, number)]);
        let extensions = vec![
            Extension::Authority {
                is_one: true,
                depth: None,
            },
            Extension::KeyUsage(SIGNS_CERTIFICATES),
        ];
        Self::issue(home, name.clone(), name, *home.public(), extensions)
    }

    /// A certificate that makes the owner of `key` the member `node` of the
    /// home whose key is `home` and whose certificate is `root`.
    ///
    /// # Errors
    /// It cannot be signed.
    pub fn of_member(
        home: &KeyPair,
        root: &Self,
        fabric: u64,
        node: u64,
        key: &PublicKey,
    ) -> Result<Self, MatterError> {
        let name = Name(vec![Part::Number(NODE, node), Part::Number(FABRIC, fabric)]);
        let extensions = vec![
            Extension::Authority {
                is_one: false,
                depth: None,
            },
            Extension::KeyUsage(SIGNS),
            Extension::Purposes(vec![CLIENT, SERVER]),
        ];
        Self::issue(home, root.subject.clone(), name, *key, extensions)
    }

    fn issue(
        home: &KeyPair,
        issuer: Name,
        subject: Name,
        key: PublicKey,
        mut extensions: Vec<Extension>,
    ) -> Result<Self, MatterError> {
        extensions.push(Extension::SubjectKey(key.short_name().to_vec()));
        extensions.push(Extension::AuthorityKey(home.public().short_name().to_vec()));
        // Positive, and as long as it looks: a zero in front would not count.
        let mut serial = random::<8>();
        serial[0] = serial[0] & 0x3F | 0x40;
        let mut certificate = Self {
            serial: serial.to_vec(),
            issuer,
            not_before: BEGINNING,
            not_after: 0,
            subject,
            key,
            extensions,
            signature: [0; 64],
        };
        certificate.signature = home.sign(&certificate.signed_part()?)?;
        Ok(certificate)
    }

    /// The key of whoever it is about.
    #[must_use]
    pub const fn key(&self) -> &PublicKey {
        &self.key
    }

    #[must_use]
    pub fn serial(&self) -> &[u8] {
        &self.serial
    }

    #[must_use]
    pub fn extensions(&self) -> &[Extension] {
        &self.extensions
    }

    /// The home it is about, if it says one.
    #[must_use]
    pub fn fabric(&self) -> Option<u64> {
        self.subject.number(FABRIC)
    }

    /// The member it is about, if it is about one.
    #[must_use]
    pub fn node(&self) -> Option<u64> {
        self.subject.number(NODE)
    }

    /// The short form.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let extensions = self.extensions.iter().map(Extension::to_value).collect();
        Value::structure([
            (1, Some(Value::Bytes(self.serial.clone()))),
            // There is one kind of signature, of key and of curve.
            (2, Some(Value::from(1_u8))),
            (3, Some(self.issuer.to_value())),
            (4, Some(Value::from(self.not_before))),
            (5, Some(Value::from(self.not_after))),
            (6, Some(self.subject.to_value())),
            (7, Some(Value::from(1_u8))),
            (8, Some(Value::from(1_u8))),
            (9, Some(Value::from(&self.key.as_bytes()[..]))),
            (10, Some(Value::List(extensions))),
            (11, Some(Value::from(&self.signature[..]))),
        ])
        .to_bytes()
    }

    /// The certificate with this short form.
    ///
    /// # Errors
    /// There is none.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MatterError> {
        let value = Value::from_bytes(bytes).map_err(|_| wrong("its form"))?;
        let field = |name| value.get(name).ok_or_else(|| wrong("its form"));
        let number = |name| {
            let number = field(name)?.number::<u32>();
            number.ok_or_else(|| wrong("a number"))
        };
        let bytes = |name| field(name)?.bytes().ok_or_else(|| wrong("its form"));
        if [number(2)?, number(7)?, number(8)?] != [1, 1, 1] {
            return Err(wrong("another kind of key"));
        }
        let Value::List(extensions) = field(10)? else {
            return Err(wrong("its form"));
        };
        let extensions = extensions.iter().map(Extension::from_value);
        Ok(Self {
            serial: bytes(1)?.to_vec(),
            issuer: Name::from_value(field(3)?)?,
            not_before: number(4)?,
            not_after: number(5)?,
            subject: Name::from_value(field(6)?)?,
            key: PublicKey::from_bytes(bytes(9)?)?,
            extensions: extensions.collect::<Result<_, _>>()?,
            signature: bytes(11)?.try_into().map_err(|_| wrong("its form"))?,
        })
    }

    /// What is signed: everything in the long form but the signature.
    fn signed_part(&self) -> Result<Vec<u8>, MatterError> {
        let version = item(0xA0, &[&der::integer(&[2])]);
        let validity = item(
            der::SEQUENCE,
            &[&time(self.not_before)?, &end(self.not_after)?],
        );
        let extensions: Vec<Vec<u8>> = self.extensions.iter().map(Extension::to_x509).collect();
        let extensions: Vec<&[u8]> = extensions.iter().map(Vec::as_slice).collect();
        let extensions = item(0xA3, &[&item(der::SEQUENCE, &extensions)]);
        Ok(item(
            der::SEQUENCE,
            &[
                &version,
                &item(der::INTEGER, &[&self.serial]),
                &der::algorithm(),
                &self.issuer.to_x509(),
                &validity,
                &self.subject.to_x509(),
                &der::public_key(self.key.as_bytes()),
                &extensions,
            ],
        ))
    }

    /// The long form.
    ///
    /// # Errors
    /// It says a time there is not.
    pub fn to_x509(&self) -> Result<Vec<u8>, MatterError> {
        let signature = der::bits(&der::signature(&self.signature));
        Ok(item(
            der::SEQUENCE,
            &[&self.signed_part()?, &der::algorithm(), &signature],
        ))
    }

    fn is_authority(&self) -> bool {
        let signs = |extension: &Extension| match extension {
            Extension::KeyUsage(usage) => usage & 0x20 != 0,
            _ => false,
        };
        self.extensions
            .iter()
            .any(|one| matches!(one, Extension::Authority { is_one: true, .. }))
            && self.extensions.iter().any(signs)
    }

    /// Whether `authority` has signed this.
    fn is_signed_by(&self, authority: &Self) -> Result<(), MatterError> {
        let own = |extension: &Extension| match extension {
            Extension::SubjectKey(name) => Some(name.clone()),
            _ => None,
        };
        let signer = |extension: &Extension| match extension {
            Extension::AuthorityKey(name) => Some(name.clone()),
            _ => None,
        };
        let named = self.extensions.iter().find_map(signer);
        if !authority.is_authority()
            || self.issuer != authority.subject
            || named != authority.extensions.iter().find_map(own)
        {
            return Err(wrong("somebody else has signed it"));
        }
        authority.key.verify(&self.signed_part()?, &self.signature)
    }
}

/// Who `node` is, if `root` has signed it, or has signed `middle`, who has.
///
/// The time is not looked at. A hub that was without power may not know it
/// yet, and would lose all of its devices. What the certificates of a home
/// say about time is up to the home itself, and this one makes them without an
/// end.
///
/// # Errors
/// A link of the chain does not hold.
pub fn check_chain(
    node: &Certificate,
    middle: Option<&Certificate>,
    root: &Certificate,
) -> Result<Member, MatterError> {
    root.is_signed_by(root)?;
    if let Some(middle) = middle {
        middle.is_signed_by(root)?;
        node.is_signed_by(middle)?;
    } else {
        node.is_signed_by(root)?;
    }
    let (Some(id), Some(fabric)) = (node.node(), node.fabric()) else {
        return Err(wrong("it is not about a member of a home"));
    };
    let others = [middle, Some(root)].into_iter().flatten();
    let mut homes = others.filter_map(Certificate::fabric);
    if node.is_authority() || homes.any(|home| home != fabric) {
        return Err(wrong("it is not about a member of this home"));
    }
    let tags = node.subject.0.iter().filter_map(|part| match part {
        Part::Number(MEMBER_TAG, number) => u32::try_from(*number).ok(),
        _ => None,
    });
    Ok(Member {
        node: id,
        fabric,
        tags: tags.collect(),
    })
}

/// The key in the request of a device for a certificate (PKCS #10), if the
/// device has signed the request with it.
///
/// # Errors
/// It is no request, or somebody else has signed it.
pub fn request_key(request: &[u8]) -> Result<PublicKey, MatterError> {
    let mut parts = Reader(request).expect(der::SEQUENCE)?.inside();
    let signed = parts.expect(der::SEQUENCE)?;
    parts.expect(der::SEQUENCE)?;
    let signature = der::read_signature(parts.expect(der::BITS)?.bits()?)?;
    let mut inside = signed.inside();
    inside.expect(der::INTEGER)?;
    inside.expect(der::SEQUENCE)?;
    let key = inside.expect(der::SEQUENCE)?;
    let key = PublicKey::from_bytes(der::read_public_key(&key)?)?;
    key.verify(signed.whole, &signature)?;
    Ok(key)
}

/// The end of a certificate, where 0 is never (6.5.7).
fn end(seconds: u32) -> Result<Vec<u8>, MatterError> {
    if seconds == 0 {
        return Ok(item(der::LONG_TIME, &[b"99991231235959Z"]));
    }
    time(seconds)
}

/// The moment `seconds` after the beginning of 2000, as X.509 writes it: the
/// year with two digits before 2050, and with four from then on.
fn time(seconds: u32) -> Result<Vec<u8>, MatterError> {
    let (days, second) = (seconds / 86_400, seconds % 86_400);
    // Years begin in March here, so that the odd day is the last one. 2000 was
    // a leap year, and 2100, the only year in this range that is none, is
    // counted by the rule of the calendar (Hinnant, "days_from_civil").
    let days = days + 730_425;
    let era = days / 146_097;
    let day = days % 146_097;
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + next;
    let (hour, minute, second) = (second / 3_600, second / 60 % 60, second % 60);
    let rest = format!("{month:02}{day:02}{hour:02}{minute:02}{second:02}Z");
    match year {
        2000..=2049 => {
            let text = format!("{:02}{rest}", year - 2000);
            Ok(item(der::UTC_TIME, &[text.as_bytes()]))
        }
        2050..=9999 => Ok(item(der::LONG_TIME, &[format!("{year}{rest}").as_bytes()])),
        _ => Err(wrong("a time")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// A certificate can say to which home it belongs, and then so do those it
    /// has signed.
    #[test]
    fn all_in_a_chain_belong_to_the_same_home() -> TestResult {
        let home = KeyPair::generate();
        for (fabric, is_the_same) in [(5, true), (6, false)] {
            let mut root = Certificate::of_home(&home, 1)?;
            root.subject.0.push(Part::Number(FABRIC, fabric));
            root.issuer = root.subject.clone();
            root.signature = home.sign(&root.signed_part()?)?;
            let node = Certificate::of_member(&home, &root, 5, 2, home.public())?;
            assert_eq!(check_chain(&node, None, &root).is_ok(), is_the_same);
        }
        Ok(())
    }

    /// Whoever may sign certificates is no device, whatever its name says.
    #[test]
    fn an_authority_with_the_name_of_a_device_is_none() -> TestResult {
        let home = KeyPair::generate();
        let root = Certificate::of_home(&home, 1)?;
        let mut node = Certificate::of_member(&home, &root, 5, 2, home.public())?;
        check_chain(&node, None, &root)?;
        node.extensions = root.extensions.clone();
        node.signature = home.sign(&node.signed_part()?)?;
        assert!(check_chain(&node, None, &root).is_err());
        Ok(())
    }
}
