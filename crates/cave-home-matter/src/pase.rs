// SPDX-License-Identifier: Apache-2.0
//! PASE: the first session with a device, which only the code on its box opens
//! (Matter core specification, 4.14.1).
//!
//! Each side is a chain of steps, and a step takes the message of the other
//! side and gives the next one of its own. So none can be left out, and none
//! can be made twice. Sending and waiting is not done here
//! ([`crate::link`]).
//!
//! | | hub | device |
//! |---|---|---|
//! | how its passcode is made into a key | [`Commissioner::begin`] | [`Device::on_request`] |
//! | the two shares | [`Commissioner::on_response`] | [`Answering::on_pake1`] |
//! | who has the key | [`Agreeing::on_pake2`] | [`Confirming::on_pake3`] |

use crate::crypto::random;
use crate::error::{MatterError, Result};
use crate::session::{SessionKeys, Timing, exact, incomplete, read, session_id};
use crate::spake2p::{Knowledge, Party, ROUNDS, SALT, Verifier, matter_context};
use crate::tlv::Value;
use hmac::digest::CtOutput;
use hmac::digest::generic_array::GenericArray;

/// The most rounds a device may ask for (3.9).
pub const ITERATION_COUNT_MAX: u32 = *ROUNDS.end();
/// The fewest rounds that are safe (3.9).
pub const ITERATION_COUNT_MIN: u32 = *ROUNDS.start();

/// How a passcode is made into a key. The device says it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PbkdfParameters {
    pub iterations: u32,
    pub salt: Vec<u8>,
}

impl PbkdfParameters {
    /// Check the parameters against the ranges of the spec.
    ///
    /// # Errors
    /// [`MatterError::Handshake`] if the iteration count is outside
    /// the range from [`ITERATION_COUNT_MIN`] to [`ITERATION_COUNT_MAX`], or the
    /// salt is not 16 to 32 bytes long.
    pub fn validate(&self) -> Result<()> {
        if !ROUNDS.contains(&self.iterations) {
            return Err(MatterError::Handshake(format!(
                "PBKDF iterations {} out of range",
                self.iterations
            )));
        }
        if !SALT.contains(&self.salt.len()) {
            return Err(MatterError::Handshake(format!(
                "PBKDF salt length {} not in [16, 32]",
                self.salt.len()
            )));
        }
        Ok(())
    }
}

/// The session both sides have in the end.
#[derive(Debug, Clone)]
pub struct Established {
    pub keys: SessionKeys,
    /// By which number the other side calls it.
    pub peer_session: u16,
    /// How fast the other side answers, if it has said so.
    pub timing: Option<Timing>,
}

impl Established {
    fn new(key: &[u8; 16], peer_session: u16, timing: Option<Timing>) -> Result<Self> {
        Ok(Self {
            keys: SessionKeys::derive(key, &[], b"SessionKeys")?,
            peer_session,
            timing,
        })
    }
}

/// Whether two proofs are the same, without telling by the time it takes how
/// much of them is.
fn is_same(one: &[u8; 32], other: &[u8; 32]) -> bool {
    type Proof = CtOutput<crate::mac::HmacSha256>;
    let proof = |bytes: &[u8; 32]| Proof::new(GenericArray::clone_from_slice(bytes));
    proof(one) == proof(other)
}

fn other_code() -> MatterError {
    MatterError::Handshake("the device has another code".into())
}

/// The hub, which knows the code.
pub struct Commissioner {
    passcode: u32,
    random: [u8; 32],
    request: Vec<u8>,
}

impl Commissioner {
    /// Begin, with `session` as our number for the new session. Returns the
    /// first message.
    #[must_use]
    pub fn begin(passcode: u32, session: u16) -> (Self, Vec<u8>) {
        let random = random();
        let request = Value::structure([
            (1, Some(Value::from(&random[..]))),
            (2, Some(Value::from(session))),
            // The passcode with the number 0 is the one on the box.
            (3, Some(Value::from(0_u16))),
            // We do not know yet how it is made into a key.
            (4, Some(Value::Bool(false))),
        ])
        .to_bytes();
        let hub = Self {
            passcode,
            random,
            request: request.clone(),
        };
        (hub, request)
    }

    /// The device has said how a passcode is made into a key.
    ///
    /// # Errors
    /// It answers something else, or asks for what no device may.
    pub fn on_response(self, response: &[u8]) -> Result<(Agreeing, Vec<u8>)> {
        let value = read(response)?;
        if exact::<32>(&value, 1)? != self.random {
            return Err(MatterError::Handshake("an answer to another call".into()));
        }
        let how = value.get(4).ok_or_else(|| incomplete(4))?;
        let parameters = PbkdfParameters {
            iterations: how
                .get(1)
                .and_then(Value::number)
                .ok_or_else(|| incomplete(1))?,
            salt: how
                .get(2)
                .and_then(Value::bytes)
                .ok_or_else(|| incomplete(2))?
                .to_vec(),
        };
        parameters.validate()?;
        let knowledge =
            Knowledge::from_passcode(self.passcode, &parameters.salt, parameters.iterations)?;
        let party = Party::prover(&knowledge);
        let pake1 = Value::structure([(1, Some(Value::from(&party.share()[..])))]).to_bytes();
        let agreeing = Agreeing {
            party,
            context: matter_context(&self.request, response),
            peer_session: session_id(&value, 3)?,
            timing: value.get(5).map(Timing::from_value),
        };
        Ok((agreeing, pake1))
    }
}

/// The hub, which has sent its share.
pub struct Agreeing {
    party: Party,
    context: [u8; 32],
    peer_session: u16,
    timing: Option<Timing>,
}

impl Agreeing {
    /// The device has sent its share, and shown that it has the key.
    ///
    /// # Errors
    /// It has another key, because it has another code.
    pub fn on_pake2(self, pake2: &[u8]) -> Result<(Established, Vec<u8>)> {
        let value = read(pake2)?;
        let proofs = self.party.finish(&self.context, &exact(&value, 1)?)?;
        if !is_same(&proofs.of_verifier, &exact(&value, 2)?) {
            return Err(other_code());
        }
        let established = Established::new(&proofs.key, self.peer_session, self.timing)?;
        let pake3 = Value::structure([(1, Some(Value::from(&proofs.of_prover[..])))]);
        Ok((established, pake3.to_bytes()))
    }
}

/// The device, which waits for somebody who knows its code.
pub struct Device {
    verifier: Verifier,
    parameters: PbkdfParameters,
    session: u16,
}

impl Device {
    /// `verifier` was made with `parameters`, and `session` is the number of
    /// the device for the new session.
    #[must_use]
    pub const fn new(verifier: Verifier, parameters: PbkdfParameters, session: u16) -> Self {
        Self {
            verifier,
            parameters,
            session,
        }
    }

    /// Somebody wants to know how the passcode is made into a key.
    ///
    /// # Errors
    /// The message is none.
    pub fn on_request(
        self,
        request: &[u8],
        timing: Option<Timing>,
    ) -> Result<(Answering, Vec<u8>)> {
        let value = read(request)?;
        let how = Value::structure([
            (1, Some(Value::from(self.parameters.iterations))),
            (2, Some(Value::from(&self.parameters.salt[..]))),
        ]);
        let response = Value::structure([
            (1, Some(Value::from(&exact::<32>(&value, 1)?[..]))),
            (2, Some(Value::from(&random::<32>()[..]))),
            (3, Some(Value::from(self.session))),
            (4, Some(how)),
            (5, timing.map(Timing::to_value)),
        ])
        .to_bytes();
        let answering = Answering {
            context: matter_context(request, &response),
            verifier: self.verifier,
            peer_session: session_id(&value, 2)?,
            timing: value.get(5).map(Timing::from_value),
        };
        Ok((answering, response))
    }
}

/// The device, which has said how its passcode is made into a key.
pub struct Answering {
    verifier: Verifier,
    context: [u8; 32],
    peer_session: u16,
    timing: Option<Timing>,
}

impl Answering {
    /// The hub has sent its share.
    ///
    /// # Errors
    /// The message is none.
    pub fn on_pake1(self, pake1: &[u8]) -> Result<(Confirming, Vec<u8>)> {
        let party = Party::verifier(&self.verifier);
        let proofs = party.finish(&self.context, &exact(&read(pake1)?, 1)?)?;
        let pake2 = Value::structure([
            (1, Some(Value::from(&party.share()[..]))),
            (2, Some(Value::from(&proofs.of_verifier[..]))),
        ]);
        let confirming = Confirming {
            expected: proofs.of_prover,
            established: Established::new(&proofs.key, self.peer_session, self.timing)?,
        };
        Ok((confirming, pake2.to_bytes()))
    }
}

/// The device, which waits for the proof that the hub has the key.
pub struct Confirming {
    expected: [u8; 32],
    established: Established,
}

impl Confirming {
    /// # Errors
    /// The hub has another key, because it has another code.
    pub fn on_pake3(self, pake3: &[u8]) -> Result<Established> {
        if is_same(&self.expected, &exact(&read(pake3)?, 1)?) {
            Ok(self.established)
        } else {
            Err(other_code())
        }
    }
}
