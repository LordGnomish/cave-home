// SPDX-License-Identifier: Apache-2.0
//! Adding a device to the home (Matter core specification, 5.5), for a device
//! that is in the network already.
//!
//! The device is found, opened with the code from its box, and asked who it is.
//! Then it is given a certificate that makes it a member of the home, and is
//! called as such. Only when that has worked does it belong to the home:
//! everything before counts for two minutes, or until one of the two gives up.

use crate::attestation::{Findings, NotGenuine, Proof, Trusted};
use crate::case::Resumption;
use crate::cert::request_key;
use crate::client::PATIENCE;
use crate::codes::SetupCode;
use crate::crypto::random;
use crate::discovery::{Announcement, Network};
use crate::error::MatterError;
use crate::handshake::{with_member, with_passcode};
use crate::identity::Membership;
use crate::im::{Attribute, Command, nothing};
use crate::link::{Exchange, Link, Session};
use crate::store::{Authority, new_node};
use crate::tlv::Value;
use crate::x509::X509;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout_at};

/// The clusters that a device is added with.
const BASIC_INFORMATION: u32 = 0x28;
const GENERAL_COMMISSIONING: u32 = 0x30;
const OPERATIONAL_CREDENTIALS: u32 = 0x3E;

/// How many seconds a device waits for the rest before it goes back to how it
/// was.
const FAIL_SAFE: u16 = 120;

/// How long devices that were found are still called after the search is over.
const MORE: Duration = Duration::from_secs(10);

/// Which country the device is in. Nobody has told us, and this says so
/// (11.10.7.4).
const NO_COUNTRY: &str = "XX";

/// Who has made the hub. The project has no number of its own from the
/// alliance, and this one is for those who have none (2.5.2.1).
const OWN_MAKER: u16 = 0xFFF1;

/// What the home is called in the list of homes that a device can show in the
/// app of another maker.
const HOME_LABEL: &str = "cave-home";

/// Why a device was not added. The sentences are for whoever typed the code.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum JoinError {
    #[error(
        "no new device with this code was found — check that it has power and is in your home \
         network, and that it waits to be added: its light usually blinks then"
    )]
    NotFound,
    #[error("the code does not fit the device — check the digits and type them once more")]
    OtherCode,
    #[error(
        "the device is not what it says it is, so your home has not taken it — ask the shop where \
         you bought it"
    )]
    NotGenuine(NotGenuine),
    #[error("the device could not be added ({0}) — switch it off and on, and try again")]
    Refused(String),
    #[error(
        "the device was found and does not answer any more — move it closer to your router, and \
         try again"
    )]
    Lost,
    #[error(
        "your home could not remember the device ({0}), so it has let it go again — add it once \
         more"
    )]
    NotSaved(String),
    /// The same, and the device could not be told.
    #[error(
        "your home could not remember the device ({0}) — reset the device as its manual says, and \
         add it once more"
    )]
    NotLetGo(String),
}

/// Have the device say in the app of another maker which home this is. It only
/// looks nicer, and whoever has added the device remembers it before.
pub async fn sign(session: &Session) {
    let label = Value::structure([(0, Some(Value::from(HOME_LABEL)))]);
    let _ = ask(session, OPERATIONAL_CREDENTIALS, 9, label).await;
}

/// Have the device in `session` forget the home. Returns whether it says that
/// it has.
pub async fn leave(session: &Session) -> bool {
    // Which of its homes we are. The others are none of our business, so
    // nobody guesses.
    let own = Attribute {
        endpoint: 0,
        cluster: OPERATIONAL_CREDENTIALS,
        attribute: 5,
    };
    let index = session.read_one(own).await.ok();
    let Some(index) = index.and_then(|index| index.number::<u8>()) else {
        return false;
    };
    let fields = Value::structure([(0, Some(Value::from(index)))]);
    let left = ask(session, OPERATIONAL_CREDENTIALS, 0x0A, fields).await;
    left.is_ok()
}

/// What adding a device takes.
#[derive(Clone)]
pub struct Hub {
    pub link: Link,
    pub network: Network,
    pub authority: Arc<Authority>,
    /// The hub as a member of its home.
    pub us: Arc<Membership>,
    pub trusted: Arc<Trusted>,
    /// How long to look for a device.
    pub patience: Duration,
}

/// A device that belongs to the home now.
#[derive(Debug)]
pub struct Added {
    pub node: u64,
    pub maker: u16,
    pub product: u16,
    pub findings: Findings,
    pub address: SocketAddr,
    pub session: Session,
    pub resumption: Resumption,
}

fn refused(error: &MatterError) -> JoinError {
    match error {
        MatterError::Timeout => JoinError::Lost,
        error => JoinError::Refused(error.to_string()),
    }
}

/// A command of the endpoint every device has for itself.
const fn command(cluster: u32, command: u32) -> Command {
    Command {
        endpoint: 0,
        cluster,
        command,
    }
}

/// Have the device do something, and take a look at how it says it went, which
/// is in the first field of the answers of these commands.
async fn ask(
    session: &Session,
    cluster: u32,
    number: u32,
    fields: Value,
) -> Result<Value, JoinError> {
    let answer = session.invoke(command(cluster, number), fields).await;
    let answer = answer.map_err(|error| refused(&error))?;
    let answer = answer.unwrap_or_else(nothing);
    match answer.get(0).and_then(Value::number::<u8>) {
        None | Some(0) => Ok(answer),
        Some(code) => {
            // A text of the device: one short line, and only for the log.
            let text = answer.get(if cluster == GENERAL_COMMISSIONING {
                1
            } else {
                2
            });
            let text = text.and_then(Value::text).unwrap_or_default();
            let text: String = text.chars().filter(|c| !c.is_control()).take(100).collect();
            tracing::debug!(target: "cave_home_matter", code, text, "a device refuses");
            Err(JoinError::Refused(format!("reason {code}")))
        }
    }
}

fn bytes(answer: &Value, name: u8) -> Result<Vec<u8>, JoinError> {
    let bytes = answer.get(name).and_then(Value::bytes);
    bytes
        .map(<[u8]>::to_vec)
        .ok_or_else(|| JoinError::Refused("its answer is incomplete".into()))
}

impl Hub {
    /// Add the device `code` belongs to. What the device begins from then on
    /// goes to `calls`.
    ///
    /// # Errors
    /// It was not added, and is as it was.
    pub async fn add(
        &self,
        code: &SetupCode,
        calls: mpsc::Sender<Exchange>,
    ) -> Result<Added, JoinError> {
        let session = self.open(code).await?;
        self.take_in(session, calls).await
    }

    /// Make the device in `session` a member of the home.
    ///
    /// # Errors
    /// It is none, and is as it was.
    pub(crate) async fn take_in(
        &self,
        session: Session,
        calls: mpsc::Sender<Exchange>,
    ) -> Result<Added, JoinError> {
        let joined = self.join(&session, calls).await;
        if joined.is_err() {
            // It waits again at once, and not only when its time is over. If
            // it does not hear this, that comes by itself.
            let fields =
                Value::structure([(0, Some(Value::from(0_u16))), (1, Some(Value::from(0_u64)))]);
            let _ = session
                .invoke(command(GENERAL_COMMISSIONING, 0), fields)
                .await;
        }
        session.close().await;
        joined
    }

    /// A session with the device `code` belongs to.
    pub(crate) async fn open(&self, code: &SetupCode) -> Result<Session, JoinError> {
        let mut changes = self.network.changes();
        let end = Instant::now() + self.patience;
        let mut tried: Vec<Announcement> = Vec::new();
        let mut error = JoinError::NotFound;
        loop {
            changes.borrow_and_update();
            for device in self.network.waiting(code) {
                if tried.contains(&device) {
                    continue;
                }
                for address in device.in_order() {
                    // There can be more of them than anybody can call.
                    if Instant::now() >= end + MORE {
                        return Err(error);
                    }
                    let session =
                        with_passcode(&self.link, address, device.timing(), code.passcode);
                    match session.await {
                        Ok(session) => return Ok(session),
                        Err(MatterError::Timeout) => error = JoinError::Lost,
                        Err(MatterError::Handshake(why)) if why.contains("code") => {
                            error = JoinError::OtherCode;
                            break;
                        }
                        Err(other) => error = refused(&other),
                    }
                }
                tried.push(device);
            }
            // Several devices can have a number that fits these digits.
            match timeout_at(end, changes.changed()).await {
                Ok(Ok(())) => {}
                _ => return Err(error),
            }
        }
    }

    async fn join(
        &self,
        session: &Session,
        calls: mpsc::Sender<Exchange>,
    ) -> Result<Added, JoinError> {
        let arm = Value::structure([
            (0, Some(Value::from(FAIL_SAFE))),
            (1, Some(Value::from(1_u64))),
        ]);
        ask(session, GENERAL_COMMISSIONING, 0, arm).await?;
        let own = |cluster, attribute| Attribute {
            endpoint: 0,
            cluster,
            attribute,
        };
        // Where the device may be used, inside or outside. It knows that
        // better than we do.
        let place = session.read_one(own(GENERAL_COMMISSIONING, 3)).await;
        let place = place.ok().and_then(|place| place.number::<u8>());
        let rules = Value::structure([
            (0, Some(Value::from(place.unwrap_or(2)))),
            (1, Some(Value::from(NO_COUNTRY))),
            (2, Some(Value::from(2_u64))),
        ]);
        ask(session, GENERAL_COMMISSIONING, 2, rules).await?;

        let number = async |attribute| {
            let value = session.read_one(own(BASIC_INFORMATION, attribute)).await;
            let value = value.map_err(|error| refused(&error))?;
            value
                .number::<u16>()
                .ok_or_else(|| JoinError::Refused("its answer is incomplete".into()))
        };
        let (maker, product) = (number(2).await?, number(4).await?);
        let (findings, key) = self.who_is_it(session, maker, product).await?;
        let node = new_node();
        self.certify(session, node, &key).await?;

        let (member, resumption, address) = self.meet(session, node, calls).await?;
        let done = ask(&member, GENERAL_COMMISSIONING, 4, nothing()).await;
        if let Err(error) = done {
            member.close().await;
            return Err(error);
        }
        Ok(Added {
            node,
            maker,
            product,
            findings,
            address,
            session: member,
            resumption,
        })
    }

    /// Ask the device who it is, and for the request for its certificate.
    /// Returns what can be said about it, and that request.
    async fn who_is_it(
        &self,
        session: &Session,
        maker: u16,
        product: u16,
    ) -> Result<(Findings, Vec<u8>), JoinError> {
        let certificate = async |kind: u8| {
            let fields = Value::structure([(0, Some(Value::from(kind)))]);
            let answer = session.invoke(command(OPERATIONAL_CREDENTIALS, 2), fields);
            let answer = answer.await.map_err(|error| refused(&error))?;
            bytes(&answer.unwrap_or_else(nothing), 0)
        };
        let (device, middle) = (certificate(1).await?, certificate(2).await?);
        let challenge = session.challenge().ok_or(JoinError::Lost)?;

        let signed = async |number, nonce: &[u8; 32]| {
            let fields = Value::structure([(0, Some(Value::from(&nonce[..])))]);
            let answer = session.invoke(command(OPERATIONAL_CREDENTIALS, number), fields);
            let answer = answer.await.map_err(|error| refused(&error))?;
            let answer = answer.unwrap_or_else(nothing);
            Ok::<_, JoinError>((bytes(&answer, 0)?, bytes(&answer, 1)?))
        };
        let nonce = random();
        let (elements, signature) = signed(0, &nonce).await?;
        let proof = Proof {
            elements,
            signature,
            challenge,
            nonce,
            device: device.clone(),
            middle,
            maker,
            product,
        };
        let findings = proof.check(&self.trusted).map_err(JoinError::NotGenuine)?;

        // The key for its certificate comes from the same device.
        let nonce = random();
        let (elements, signature) = signed(4, &nonce).await?;
        let genuine = X509::from_der(&device)
            .and_then(|device| {
                let text = [&elements[..], &challenge].concat();
                device.key().verify(&text, &signature)
            })
            .map_err(|_| JoinError::NotGenuine(NotGenuine::Signature));
        genuine?;
        let elements = Value::from_bytes(&elements).unwrap_or(Value::Null);
        if elements.get(2).and_then(Value::bytes) != Some(&nonce) {
            return Err(JoinError::NotGenuine(NotGenuine::OldAnswer));
        }
        Ok((findings, bytes(&elements, 1)?))
    }

    /// Give the device what makes it the member `node` of the home, for the key
    /// in `request`. With it goes the rule that the hub may do everything, and
    /// nobody else anything (9.10.4.2).
    async fn certify(&self, session: &Session, node: u64, request: &[u8]) -> Result<(), JoinError> {
        let key = request_key(request).map_err(|_| JoinError::NotGenuine(NotGenuine::Signature))?;
        let certificate = self.authority.certify(node, &key);
        let certificate = certificate.map_err(|error| refused(&error))?;
        let root = Value::structure([(0, Some(Value::Bytes(self.authority.root())))]);
        ask(session, OPERATIONAL_CREDENTIALS, 0x0B, root).await?;
        let member = Value::structure([
            (0, Some(Value::Bytes(certificate))),
            (2, Some(Value::from(&self.authority.epoch()[..]))),
            (3, Some(Value::from(self.authority.hub_node()))),
            (4, Some(Value::from(OWN_MAKER))),
        ]);
        ask(session, OPERATIONAL_CREDENTIALS, 6, member).await?;
        Ok(())
    }

    /// Call the device as the member `node`, where it says it is, or where it
    /// has been all the time.
    async fn meet(
        &self,
        session: &Session,
        node: u64,
        calls: mpsc::Sender<Exchange>,
    ) -> Result<(Session, Resumption, SocketAddr), JoinError> {
        let instance = self.authority.instance(node);
        let instance = instance.map_err(|error| refused(&error))?;
        let mut changes = self.network.changes();
        let end = Instant::now() + PATIENCE.min(self.patience);
        let known = session.address();
        loop {
            changes.borrow_and_update();
            if let Some(device) = self.network.member(&instance) {
                for address in device.in_order() {
                    if Instant::now() >= end {
                        break;
                    }
                    let timing = device.timing();
                    let way = (address, timing);
                    let met =
                        with_member(&self.link, way, &self.us, node, None, calls.clone()).await;
                    if let Ok((session, resumption)) = met {
                        return Ok((session, resumption, address));
                    }
                }
            }
            if !matches!(timeout_at(end, changes.changed()).await, Ok(Ok(()))) {
                break;
            }
        }
        // It does not say under its new name that it is there. It may still
        // listen.
        let address = known.ok_or(JoinError::Lost)?;
        let way = (address, crate::session::Timing::default());
        let met = with_member(&self.link, way, &self.us, node, None, calls).await;
        let (session, resumption) = met.map_err(|error| refused(&error))?;
        Ok((session, resumption, address))
    }
}
