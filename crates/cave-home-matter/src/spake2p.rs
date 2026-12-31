// SPDX-License-Identifier: Apache-2.0
//! SPAKE2+: two who know the same passcode agree on a key.
//!
//! Nobody who listens learns anything to try passcodes with (Matter core
//! specification, 3.10, and <https://www.rfc-editor.org/rfc/rfc9383>).
//!
//! The hub is the prover, who knows the passcode. The device is the verifier,
//! and needs to know only something made from it.

use crate::crypto::{derive, hash, random};
use crate::error::MatterError;
use crate::mac::hmac_sha256;
use hmac::Mac;
use p256::elliptic_curve::PrimeField;
use p256::elliptic_curve::ops::Reduce;
use p256::elliptic_curve::sec1::{FromSec1Point, ToSec1Point};
use p256::{AffinePoint, ProjectivePoint, Scalar, Sec1Point, U256};
use sha2::Sha256;

/// A point as it goes over the network.
pub type Share = [u8; 65];

/// How many rounds make a key of a passcode, at least and at most (3.9).
pub const ROUNDS: std::ops::RangeInclusive<u32> = 1_000..=100_000;

/// How long the salt of a passcode is (3.9).
pub const SALT: std::ops::RangeInclusive<usize> = 16..=32;

/// Two points nobody knows more about (RFC 9383, 4).
const M: &str = "02886e2f97ace46e55ba9dd7242579f2993b64e16ef3dcab95afd497333d8fa12f";
const N: &str = "03d8bbd6c639c62937b04d997f38c3770719c629d7014d49a24b4f98baa1292b49";

fn failed(what: &str) -> MatterError {
    MatterError::Crypto(what.to_owned())
}

/// What the passcode is worth to whoever knows it.
pub struct Knowledge {
    w0: Scalar,
    w1: Scalar,
}

/// What a device keeps of its passcode.
#[derive(Clone)]
pub struct Verifier {
    w0: Scalar,
    /// `w1` times the base point.
    l: ProjectivePoint,
}

impl Knowledge {
    /// What `passcode` is worth with this salt and so many rounds. It takes a
    /// while, which is the point of the rounds.
    ///
    /// # Errors
    /// The salt or the number of rounds is not what the specification allows.
    pub fn from_passcode(passcode: u32, salt: &[u8], rounds: u32) -> Result<Self, MatterError> {
        if !SALT.contains(&salt.len()) || !ROUNDS.contains(&rounds) {
            return Err(failed("the passcode cannot be used in this way"));
        }
        let mut long = [0; 80];
        pbkdf2::pbkdf2_hmac::<Sha256>(&passcode.to_le_bytes(), salt, rounds, &mut long);
        let (w0, w1) = long.split_at(40);
        Ok(Self {
            w0: reduced(w0)?,
            w1: reduced(w1)?,
        })
    }

    /// From the two numbers themselves, as published examples have them.
    ///
    /// # Errors
    /// One of them is larger than the curve has points.
    pub fn from_parts(w0: &[u8; 32], w1: &[u8; 32]) -> Result<Self, MatterError> {
        Ok(Self {
            w0: scalar(w0)?,
            w1: scalar(w1)?,
        })
    }

    #[must_use]
    pub fn verifier(&self) -> Verifier {
        Verifier {
            w0: self.w0,
            l: ProjectivePoint::GENERATOR * self.w1,
        }
    }
}

impl Verifier {
    /// The 97 bytes a device is given in the factory (3.10).
    ///
    /// # Errors
    /// They are something else.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MatterError> {
        let (w0, l) = bytes
            .split_first_chunk::<32>()
            .ok_or_else(|| failed("this is no verifier"))?;
        let l: Share = l.try_into().map_err(|_| failed("this is no verifier"))?;
        Ok(Self {
            w0: scalar(w0)?,
            l: point(&l)?,
        })
    }

    #[must_use]
    pub fn w0(&self) -> [u8; 32] {
        self.w0.to_repr().into()
    }

    #[must_use]
    pub fn point(&self) -> Share {
        share(&self.l)
    }
}

/// One of the two while they agree.
pub struct Party {
    role: Role,
    w0: Scalar,
    /// A number this side has thought of.
    secret: Scalar,
    share: Share,
}

enum Role {
    /// It has `w1`.
    Prover(Scalar),
    /// It has `L`.
    Verifier(ProjectivePoint),
}

/// The key, and how each side shows the other that it has it.
pub struct Proofs {
    pub key: [u8; 16],
    /// What the prover sends.
    pub of_prover: [u8; 32],
    /// What the verifier sends.
    pub of_verifier: [u8; 32],
}

impl Party {
    #[must_use]
    pub fn prover(knowledge: &Knowledge) -> Self {
        Self::new(knowledge.w0, Role::Prover(knowledge.w1), some_scalar())
    }

    #[must_use]
    pub fn verifier(verifier: &Verifier) -> Self {
        Self::new(verifier.w0, Role::Verifier(verifier.l), some_scalar())
    }

    /// A prover that has thought of `secret`, for published examples.
    ///
    /// # Errors
    /// It is larger than the curve has points.
    pub fn prover_with(knowledge: &Knowledge, secret: &[u8; 32]) -> Result<Self, MatterError> {
        let role = Role::Prover(knowledge.w1);
        Ok(Self::new(knowledge.w0, role, scalar(secret)?))
    }

    /// A verifier that has thought of `secret`, for published examples.
    ///
    /// # Errors
    /// It is larger than the curve has points.
    pub fn verifier_with(verifier: &Verifier, secret: &[u8; 32]) -> Result<Self, MatterError> {
        let role = Role::Verifier(verifier.l);
        Ok(Self::new(verifier.w0, role, scalar(secret)?))
    }

    fn new(w0: Scalar, role: Role, secret: Scalar) -> Self {
        let own = match role {
            Role::Prover(_) => fixed(M),
            Role::Verifier(_) => fixed(N),
        };
        Self {
            share: share(&(ProjectivePoint::GENERATOR * secret + own * w0)),
            role,
            w0,
            secret,
        }
    }

    /// What the other side is told.
    #[must_use]
    pub const fn share(&self) -> &Share {
        &self.share
    }

    /// The key with the side that has sent `other`, after a conversation whose
    /// hash is `context`.
    ///
    /// # Errors
    /// `other` is no point of the curve.
    pub fn finish(&self, context: &[u8; 32], other: &Share) -> Result<Proofs, MatterError> {
        self.finish_as(context, &[], &[], other)
    }

    /// [`finish`](Self::finish) for two that have names. In Matter they have
    /// none.
    ///
    /// # Errors
    /// `other` is no point of the curve.
    pub fn finish_as(
        &self,
        context: &[u8],
        prover: &[u8],
        verifier: &[u8],
        other: &Share,
    ) -> Result<Proofs, MatterError> {
        // The curve has a prime number of points, so every point but the one at
        // infinity, which cannot be written in this form, is good.
        let theirs = point(other)?;
        let (from_prover, from_verifier, first, second) = match &self.role {
            Role::Prover(w1) => {
                let base = theirs - fixed(N) * self.w0;
                (&self.share, other, base * self.secret, base * w1)
            }
            Role::Verifier(l) => {
                let base = theirs - fixed(M) * self.w0;
                (other, &self.share, base * self.secret, l * &self.secret)
            }
        };
        let mut said = Vec::new();
        for part in [
            context,
            prover,
            verifier,
            &share(&fixed(M)),
            &share(&fixed(N)),
            from_prover,
            from_verifier,
            &share(&first),
            &share(&second),
            &self.w0.to_repr(),
        ] {
            said.extend((part.len() as u64).to_le_bytes());
            said.extend(part);
        }
        let secret = hash(&[&said]);
        let (ka, ke) = secret.split_at(16);
        let confirm: [u8; 32] = derive(ka, &[], b"ConfirmationKeys")?;
        let (of_prover, of_verifier) = confirm.split_at(16);
        let proof = |key: &[u8], share: &Share| -> [u8; 32] {
            let mut mac = hmac_sha256(key);
            mac.update(share);
            mac.finalize().into_bytes().into()
        };
        let mut key = [0; 16];
        key.copy_from_slice(ke);
        Ok(Proofs {
            key,
            of_prover: proof(of_prover, from_verifier),
            of_verifier: proof(of_verifier, from_prover),
        })
    }
}

/// The hash of what the two have said before (4.14.1.2): the question for the
/// salt and its answer, as they went over the network.
#[must_use]
pub fn matter_context(request: &[u8], response: &[u8]) -> [u8; 32] {
    hash(&[b"CHIP PAKE V1 Commissioning", request, response])
}

fn some_scalar() -> Scalar {
    // 40 bytes, so that no number is more likely than another one.
    reduce(&random())
}

/// The number in 40 bytes, without the multiples of the order of the curve.
fn reduced(bytes: &[u8]) -> Result<Scalar, MatterError> {
    let bytes = bytes.try_into().map_err(|_| failed("this is no number"))?;
    Ok(reduce(bytes))
}

/// The same: the first 8 bytes times 2^256, and the other 32.
fn reduce(bytes: &[u8; 40]) -> Scalar {
    let part = |number: U256| <Scalar as Reduce<U256>>::reduce(&number);
    let mut high = [0; 32];
    high[24..].copy_from_slice(&bytes[..8]);
    let two_to_256 = part(U256::MAX) + Scalar::ONE;
    part(U256::from_be_slice(&high)) * two_to_256 + part(U256::from_be_slice(&bytes[8..]))
}

fn scalar(bytes: &[u8; 32]) -> Result<Scalar, MatterError> {
    Option::from(Scalar::from_repr((*bytes).into())).ok_or_else(|| failed("this is no number"))
}

fn point(bytes: &Share) -> Result<ProjectivePoint, MatterError> {
    let encoded = Sec1Point::from_bytes(bytes).map_err(|_| failed("this is no point"))?;
    Option::<AffinePoint>::from(AffinePoint::from_sec1_point(&encoded))
        .map(ProjectivePoint::from)
        .ok_or_else(|| failed("this is no point"))
}

fn share(point: &ProjectivePoint) -> Share {
    let mut bytes = [0; 65];
    let encoded = point.to_affine().to_sec1_point(false);
    // The point at infinity is one byte long. No share ever is that point but
    // with a chance of one in 2^256, and nobody takes it then.
    if let Ok(long) = encoded.as_bytes().try_into() {
        bytes = long;
    }
    bytes
}

/// The point that `text` writes down.
fn fixed(text: &str) -> ProjectivePoint {
    text.parse::<Sec1Point>()
        .ok()
        .and_then(|encoded| Option::<AffinePoint>::from(AffinePoint::from_sec1_point(&encoded)))
        .map(ProjectivePoint::from)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{PrimeField, U256, hash, reduce, reduced};
    use p256::elliptic_curve::Curve;
    use p256::elliptic_curve::bigint::{ArrayEncoding, U384};

    /// At the edges, and for 300 numbers that a rule makes.
    #[test]
    fn a_reduced_number_is_the_rest_of_a_division() -> Result<(), std::array::TryFromSliceError> {
        let order = p256::NistP256::ORDER;
        let (one, wide, full) = (U384::ONE, order.as_ref().resize(), U256::MAX.resize());
        let all = U384::MAX.wrapping_shr(64);
        let edges = [
            U384::ZERO,
            wide - one,
            wide,
            wide + one,
            full,
            full + one,
            all,
        ];
        let others = (0..300_u16).map(|number| {
            let made = |part: &[u8]| hash(&[part, &number.to_be_bytes()]);
            U384::from_be_slice(&[&[0; 8], &made(b"high")[..8], &made(b"low")].concat())
        });
        for number in edges.into_iter().chain(others) {
            let bytes = number.to_be_byte_array();
            let rest: U256 = number.rem(order.as_nz_ref());
            let found = reduce(bytes[8..].try_into()?).to_repr();
            assert_eq!(found, rest.to_be_byte_array(), "{number}");
        }
        assert!(reduced(&[0; 39]).is_err() && reduced(&[0; 41]).is_err());
        Ok(())
    }
}
