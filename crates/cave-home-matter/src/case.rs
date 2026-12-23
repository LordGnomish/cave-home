// SPDX-License-Identifier: Apache-2.0
//! CASE: the session of two members of a home, who show each other their
//! certificates (Matter core specification, 4.14.2).
//!
//! Like [`crate::pase`], each side is a chain of steps. Two who have had a
//! session before can go on from that one ([`Resumption`]): it takes two
//! messages less, and a small device a second less of work. If one of them has
//! forgotten it, they make a new one without noticing.
//!
//! | | who calls | who is called |
//! |---|---|---|
//! | the call | [`Initiator::begin`] | [`Responder::on_sigma1`] |
//! | the answer | [`Initiator::on_sigma2`], [`Initiator::on_sigma2_resume`] | |
//! | the certificate of the caller | | [`Responder::on_sigma3`] |

use crate::cert::{Certificate, Member, check_chain};
use crate::crypto::{Key, KeyPair, Nonce, PublicKey, derive, hash, open, random, seal};
use crate::error::{MatterError, Result};
use crate::identity::{Membership, destination_id};
use crate::session::{SessionKeys, Timing, exact, incomplete, read, session_id};
use crate::tlv::Value;
use std::fmt;

/// What each sealed part has as a nonce. A key is used for one of them, once.
const SECOND: &Nonce = b"NCASE_Sigma2N";
const THIRD: &Nonce = b"NCASE_Sigma3N";
const RESUME_FIRST: &Nonce = b"NCASE_SigmaS1";
const RESUME_SECOND: &Nonce = b"NCASE_SigmaS2";

/// What both remember of a session, to go on from there the next time.
#[derive(Clone, PartialEq, Eq)]
pub struct Resumption {
    /// How they call it. It is another one after each time.
    pub id: [u8; 16],
    /// What only the two know.
    pub secret: [u8; 32],
    /// Who the other one is.
    pub peer: Member,
}

/// It does not show the secret.
impl fmt::Debug for Resumption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resumption")
            .field("peer", &self.peer)
            .finish_non_exhaustive()
    }
}

/// The session both sides have in the end.
#[derive(Debug, Clone)]
pub struct Established {
    pub keys: SessionKeys,
    /// By which number the other side calls it.
    pub peer_session: u16,
    /// Who the other side is.
    pub peer: Member,
    /// How fast it answers, if it has said so.
    pub timing: Option<Timing>,
    /// What to remember for the next time.
    pub resumption: Resumption,
}

/// What a session that goes on from an earlier one has of it.
struct Earlier<'a> {
    random: &'a [u8; 32],
    secret: &'a [u8; 32],
}

impl Earlier<'_> {
    /// The seal that shows that somebody knows the secret (4.14.2.6.1).
    fn seal(&self, id: &[u8; 16], info: &[u8], nonce: &Nonce) -> Result<Vec<u8>> {
        let key: Key = derive(self.secret, &[&self.random[..], id].concat(), info)?;
        seal(&key, nonce, &[], &[])
    }

    fn check(&self, id: &[u8; 16], info: &[u8], nonce: &Nonce, sealed: &[u8]) -> Result<()> {
        let key: Key = derive(self.secret, &[&self.random[..], id].concat(), info)?;
        open(&key, nonce, &[], sealed).map(|_| ())
    }

    fn keys(&self, id: &[u8; 16]) -> Result<SessionKeys> {
        let salt = [&self.random[..], id].concat();
        SessionKeys::derive(self.secret, &salt, b"SessionResumptionKeys")
    }
}

const FIRST_INFO: &[u8] = b"Sigma1_Resume";
const SECOND_INFO: &[u8] = b"Sigma2_Resume";

/// What one side signs: its certificates, and the two keys of this
/// conversation with its own first.
fn to_be_signed(
    certificate: &[u8],
    middle: Option<&[u8]>,
    own: &PublicKey,
    other: &PublicKey,
) -> Vec<u8> {
    Value::structure([
        (1, Some(Value::from(certificate))),
        (2, middle.map(Value::from)),
        (3, Some(Value::from(&own.as_bytes()[..]))),
        (4, Some(Value::from(&other.as_bytes()[..]))),
    ])
    .to_bytes()
}

/// The sealed part in which `us` shows its certificates.
fn show(
    us: &Membership,
    own: &PublicKey,
    other: &PublicKey,
    id: Option<&[u8; 16]>,
    (key, nonce): (&Key, &Nonce),
) -> Result<Vec<u8>> {
    let middle = us.middle.as_deref();
    let signature = us
        .key
        .sign(&to_be_signed(&us.certificate, middle, own, other))?;
    let plain = Value::structure([
        (1, Some(Value::from(&us.certificate[..]))),
        (2, middle.map(Value::from)),
        (3, Some(Value::from(&signature[..]))),
        (4, id.map(|id| Value::from(&id[..]))),
    ]);
    seal(key, nonce, &[], &plain.to_bytes())
}

/// Who has shown its certificates in `sealed`, and what else is in there.
fn check(
    us: &Membership,
    own: &PublicKey,
    other: &PublicKey,
    sealed: &[u8],
    (key, nonce): (&Key, &Nonce),
) -> Result<(Member, Value)> {
    let value = read(&open(key, nonce, &[], sealed)?)?;
    let bytes = |name| value.get(name).and_then(Value::bytes);
    let certificate = bytes(1).ok_or_else(|| incomplete(1))?;
    let middle = bytes(2);
    let node = Certificate::from_bytes(certificate)?;
    let between = middle.map(Certificate::from_bytes).transpose()?;
    let member = check_chain(&node, between.as_ref(), &us.root)?;
    if member.fabric != us.fabric() {
        return Err(MatterError::Fabric("it belongs to another home".into()));
    }
    let signed = to_be_signed(certificate, middle, other, own);
    let signature = bytes(3).ok_or_else(|| incomplete(3))?;
    node.key().verify(&signed, signature)?;
    Ok((member, value))
}

fn second_key(
    us: &Membership,
    shared: &[u8; 32],
    random: &[u8; 32],
    responder: &PublicKey,
    sigma1: &[u8],
) -> Result<Key> {
    let said = hash(&[sigma1]);
    let salt = [&us.group[..], random, responder.as_bytes(), &said].concat();
    derive(shared, &salt, b"Sigma2")
}

fn third_key(us: &Membership, shared: &[u8; 32], said: &[&[u8]]) -> Result<Key> {
    derive(shared, &[&us.group[..], &hash(said)].concat(), b"Sigma3")
}

fn session_keys(us: &Membership, shared: &[u8; 32], said: &[&[u8]]) -> Result<SessionKeys> {
    let salt = [&us.group[..], &hash(said)].concat();
    SessionKeys::derive(shared, &salt, b"SessionKeys")
}

/// Whoever calls, and waits for an answer.
#[derive(Clone)]
pub struct Initiator {
    node: u64,
    random: [u8; 32],
    key: KeyPair,
    sigma1: Vec<u8>,
    known: Option<Resumption>,
}

impl Initiator {
    /// Call the member `node` of the home of `us`, with `session` as our number
    /// for the new session, and with what is `known` of the last one. Returns
    /// the first message.
    ///
    /// # Errors
    /// None that can happen.
    pub fn begin(
        us: &Membership,
        node: u64,
        session: u16,
        known: Option<&Resumption>,
    ) -> Result<(Self, Vec<u8>)> {
        let (random, key) = (random(), KeyPair::generate());
        let destination = destination_id(&us.group, &random, us.root.key(), us.fabric(), node);
        let sealed = known
            .map(|known| {
                let earlier = Earlier {
                    random: &random,
                    secret: &known.secret,
                };
                earlier.seal(&known.id, FIRST_INFO, RESUME_FIRST)
            })
            .transpose()?;
        let sigma1 = Value::structure([
            (1, Some(Value::from(&random[..]))),
            (2, Some(Value::from(session))),
            (3, Some(Value::from(&destination[..]))),
            (4, Some(Value::from(&key.public().as_bytes()[..]))),
            (6, known.map(|known| Value::from(&known.id[..]))),
            (7, sealed.map(Value::Bytes)),
        ])
        .to_bytes();
        let initiator = Self {
            node,
            random,
            key,
            sigma1: sigma1.clone(),
            known: known.cloned(),
        };
        Ok((initiator, sigma1))
    }

    /// The other side has shown its certificates. Returns the session, and the
    /// message that shows ours.
    ///
    /// # Errors
    /// It is not the member that was called.
    pub fn on_sigma2(self, us: &Membership, sigma2: &[u8]) -> Result<(Established, Vec<u8>)> {
        let value = read(sigma2)?;
        let random = exact(&value, 1)?;
        let theirs = PublicKey::from_bytes(&exact::<65>(&value, 3)?)?;
        let sealed = value
            .get(4)
            .and_then(Value::bytes)
            .ok_or_else(|| incomplete(4))?;
        let shared = self.key.agree(&theirs)?;
        let own = self.key.public();
        let key = second_key(us, &shared, &random, &theirs, &self.sigma1)?;
        let (peer, inside) = check(us, own, &theirs, sealed, (&key, SECOND))?;
        if peer.node != self.node {
            return Err(MatterError::Fabric("another device has answered".into()));
        }
        let key = third_key(us, &shared, &[&self.sigma1, sigma2])?;
        let sealed = show(us, own, &theirs, None, (&key, THIRD))?;
        let sigma3 = Value::structure([(1, Some(Value::Bytes(sealed)))]).to_bytes();
        let established = Established {
            keys: session_keys(us, &shared, &[&self.sigma1, sigma2, &sigma3])?,
            peer_session: session_id(&value, 2)?,
            timing: value.get(5).map(Timing::from_value),
            resumption: Resumption {
                id: exact(&inside, 4)?,
                secret: shared,
                peer: peer.clone(),
            },
            peer,
        };
        Ok((established, sigma3))
    }

    /// The other side goes on from the last session.
    ///
    /// # Errors
    /// Nobody has asked it to, or it does not know the last session.
    pub fn on_sigma2_resume(self, sigma2: &[u8]) -> Result<Established> {
        let known = self
            .known
            .ok_or_else(|| MatterError::Handshake("there was no session before".into()))?;
        let value = read(sigma2)?;
        let id = exact(&value, 1)?;
        let earlier = Earlier {
            random: &self.random,
            secret: &known.secret,
        };
        earlier.check(&id, SECOND_INFO, RESUME_SECOND, &exact::<16>(&value, 2)?)?;
        Ok(Established {
            keys: earlier.keys(&known.id)?,
            peer_session: session_id(&value, 3)?,
            peer: known.peer.clone(),
            timing: value.get(4).map(Timing::from_value),
            resumption: Resumption { id, ..known },
        })
    }
}

/// Whoever is called, after its answer.
pub struct Responder {
    shared: [u8; 32],
    key: KeyPair,
    theirs: PublicKey,
    sigma1: Vec<u8>,
    sigma2: Vec<u8>,
    peer_session: u16,
    timing: Option<Timing>,
    id: [u8; 16],
}

/// How a call is answered.
pub enum Answer {
    /// With our certificates. Those of the caller are missing.
    Full(Responder, Vec<u8>),
    /// By going on from the last session.
    Resumed(Established, Vec<u8>),
}

impl Responder {
    /// Somebody calls. `session` is our number for the new session, and
    /// `remembers` finds what is known of an earlier one by its name.
    ///
    /// # Errors
    /// Somebody else is meant.
    pub fn on_sigma1(
        us: &Membership,
        session: u16,
        sigma1: &[u8],
        remembers: impl FnOnce(&[u8; 16]) -> Option<Resumption>,
    ) -> Result<Answer> {
        let value = read(sigma1)?;
        let random: [u8; 32] = exact(&value, 1)?;
        let peer_session = session_id(&value, 2)?;
        let timing = value.get(5).map(Timing::from_value);
        let new_id = crate::crypto::random();

        let resumed = exact::<16>(&value, 6).ok().zip(exact::<16>(&value, 7).ok());
        let resumed = resumed.and_then(|(id, sealed)| {
            let known = remembers(&id)?;
            let earlier = Earlier {
                random: &random,
                secret: &known.secret,
            };
            earlier.check(&id, FIRST_INFO, RESUME_FIRST, &sealed).ok()?;
            Some(known)
        });
        if let Some(known) = resumed {
            let earlier = Earlier {
                random: &random,
                secret: &known.secret,
            };
            let sealed = earlier.seal(&new_id, SECOND_INFO, RESUME_SECOND)?;
            let sigma2 = Value::structure([
                (1, Some(Value::from(&new_id[..]))),
                (2, Some(Value::Bytes(sealed))),
                (3, Some(Value::from(session))),
            ]);
            let established = Established {
                keys: earlier.keys(&known.id)?,
                peer_session,
                peer: known.peer.clone(),
                timing,
                resumption: Resumption {
                    id: new_id,
                    ..known
                },
            };
            return Ok(Answer::Resumed(established, sigma2.to_bytes()));
        }

        let own = destination_id(&us.group, &random, us.root.key(), us.fabric(), us.node());
        if exact::<32>(&value, 3)? != own {
            return Err(MatterError::Fabric("somebody else is meant".into()));
        }
        let theirs = PublicKey::from_bytes(&exact::<65>(&value, 4)?)?;
        let key = KeyPair::generate();
        let shared = key.agree(&theirs)?;
        let random = crate::crypto::random();
        let sealing = second_key(us, &shared, &random, key.public(), sigma1)?;
        let sealed = show(us, key.public(), &theirs, Some(&new_id), (&sealing, SECOND))?;
        let sigma2 = Value::structure([
            (1, Some(Value::from(&random[..]))),
            (2, Some(Value::from(session))),
            (3, Some(Value::from(&key.public().as_bytes()[..]))),
            (4, Some(Value::Bytes(sealed))),
        ])
        .to_bytes();
        let responder = Self {
            shared,
            key,
            theirs,
            sigma1: sigma1.to_vec(),
            sigma2: sigma2.clone(),
            peer_session,
            timing,
            id: new_id,
        };
        Ok(Answer::Full(responder, sigma2))
    }

    /// The caller has shown its certificates.
    ///
    /// # Errors
    /// It is no member of the home.
    pub fn on_sigma3(self, us: &Membership, sigma3: &[u8]) -> Result<Established> {
        let value = read(sigma3)?;
        let sealed = value
            .get(1)
            .and_then(Value::bytes)
            .ok_or_else(|| incomplete(1))?;
        let key = third_key(us, &self.shared, &[&self.sigma1, &self.sigma2])?;
        let own = self.key.public();
        let (peer, _) = check(us, own, &self.theirs, sealed, (&key, THIRD))?;
        Ok(Established {
            keys: session_keys(us, &self.shared, &[&self.sigma1, &self.sigma2, sigma3])?,
            peer_session: self.peer_session,
            timing: self.timing,
            resumption: Resumption {
                id: self.id,
                secret: self.shared,
                peer: peer.clone(),
            },
            peer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

    /// A member of a home of the owner of `home`.
    fn member(home: &KeyPair, root: &Certificate, fabric: u64, node: u64) -> Result<Membership> {
        let own = KeyPair::generate();
        let certificate = Certificate::of_member(home, root, fabric, node, own.public())?;
        Membership::new(
            &root.to_bytes(),
            certificate.to_bytes(),
            None,
            own,
            &[4; 16],
        )
    }

    /// Somebody can have two homes with one key.
    #[test]
    fn a_member_of_another_home_with_the_same_root_is_refused() -> TestResult {
        let (home, one, other) = (
            KeyPair::generate(),
            KeyPair::generate(),
            KeyPair::generate(),
        );
        let root = Certificate::of_home(&home, 1)?;
        let us = member(&home, &root, 1, 1)?;
        let sealing = ([7; 16], SECOND);
        for (fabric, is_one_of_us) in [(1, true), (2, false)] {
            let they = member(&home, &root, fabric, 2)?;
            let way = (&sealing.0, sealing.1);
            let shown = show(&they, other.public(), one.public(), None, way)?;
            let checked = check(&us, one.public(), other.public(), &shown, way);
            assert_eq!(checked.is_ok(), is_one_of_us, "{fabric}");
        }
        Ok(())
    }

    /// Everybody a device has talked to has its certificate. Only the device has
    /// the key that belongs to it.
    #[test]
    fn a_certificate_without_its_key_is_not_enough() -> TestResult {
        let (home, one, other) = (
            KeyPair::generate(),
            KeyPair::generate(),
            KeyPair::generate(),
        );
        let root = Certificate::of_home(&home, 1)?;
        let us = member(&home, &root, 1, 1)?;
        let mut they = member(&home, &root, 1, 2)?;
        they.key = KeyPair::generate();
        let sealing = ([7; 16], SECOND);
        let way = (&sealing.0, sealing.1);
        let shown = show(&they, other.public(), one.public(), None, way)?;
        assert!(check(&us, one.public(), other.public(), &shown, way).is_err());
        Ok(())
    }

    /// Another member knows the key of the group as well, and can answer a call
    /// that is not for it. It cannot say that it is the one that was called.
    #[test]
    fn a_member_that_was_not_called_is_refused() -> TestResult {
        let home = KeyPair::generate();
        let root = Certificate::of_home(&home, 1)?;
        let us = member(&home, &root, 1, 1)?;
        for (node, was_called) in [(2, true), (3, false)] {
            let they = member(&home, &root, 1, node)?;
            let (call, sigma1) = Initiator::begin(&us, 2, 1, None)?;
            let key = KeyPair::generate();
            let caller = call.key.public();
            let shared = key.agree(caller)?;
            let random = [5; 32];
            let sealing = second_key(&they, &shared, &random, key.public(), &sigma1)?;
            let sealed = show(
                &they,
                key.public(),
                caller,
                Some(&[6; 16]),
                (&sealing, SECOND),
            )?;
            let sigma2 = Value::structure([
                (1, Some(Value::from(&random[..]))),
                (2, Some(Value::from(2_u16))),
                (3, Some(Value::from(&key.public().as_bytes()[..]))),
                (4, Some(Value::Bytes(sealed))),
            ]);
            let answered = call.on_sigma2(&us, &sigma2.to_bytes());
            assert_eq!(answered.is_ok(), was_called, "{node}");
        }
        Ok(())
    }
}
