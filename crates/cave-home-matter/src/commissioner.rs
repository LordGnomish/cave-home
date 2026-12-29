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
use tokio::time::{Instant, timeout, timeout_at};

/// The clusters that a device is added with.
const BASIC_INFORMATION: u32 = 0x28;
const GENERAL_COMMISSIONING: u32 = 0x30;
const OPERATIONAL_CREDENTIALS: u32 = 0x3E;

/// How many seconds a device waits for the rest before it goes back to how it
/// was.
const FAIL_SAFE: u16 = 120;

/// How long devices that were found are still called after the search is over.
const MORE: Duration = Duration::from_secs(10);

/// How long the last answers of a device are waited for.
const LAST_ANSWER: Duration = Duration::from_secs(10);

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
    #[error(
        "the maker of the device wants you to agree to his terms first — add it with the app of \
         its maker, agree there, and have the app share it with your home"
    )]
    WantsConsent,
    /// It belongs to the home already, added twice or removed while it was away.
    #[error(
        "the device belongs to your home already. If your home does not show it, reset the device, \
         as its manual says, and add it once more"
    )]
    IsHere,
    #[error(
        "the device belongs to as many homes as it has room for — remove it from one of them in the \
         app it is in, or reset it, as its manual says, and add it once more"
    )]
    NoRoom,
    #[error("the device could not be added ({0}) — switch it off and on, and try again")]
    Refused(String),
    #[error(
        "the device was found and does not answer any more — move it closer to your router, and \
         try again"
    )]
    Lost,
    #[error(
        "your home could not remember the device ({0}), so it has not taken it — make room on the \
         disk of your hub, and try again"
    )]
    NotSaved(String),
    /// The network has failed at the very end. The home remembers the device.
    #[error(
        "the device does not answer any more, and may belong to your home already — wait some \
         minutes. If it does not show up, remove the Matter device that has nothing to show, and \
         try again"
    )]
    Unsure,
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
            Err(match (cluster, code) {
                (GENERAL_COMMISSIONING, code) => for_reason(code),
                // `TableFull` and `FabricConflict` (11.18.4.9).
                (OPERATIONAL_CREDENTIALS, 5) => JoinError::NoRoom,
                (OPERATIONAL_CREDENTIALS, 9) => JoinError::IsHere,
                _ => JoinError::Refused(format!("reason {code}")),
            })
        }
    }
}

fn bytes(answer: &Value, name: u8) -> Result<Vec<u8>, JoinError> {
    let bytes = answer.get(name).and_then(Value::bytes);
    bytes
        .map(<[u8]>::to_vec)
        .ok_or_else(|| JoinError::Refused("its answer is incomplete".into()))
}

/// A device that has everything a member needs, and is none yet.
#[derive(Debug)]
pub struct Nearly {
    /// The session that was opened with the code.
    session: Session,
    pub added: Added,
    calls: mpsc::Sender<Exchange>,
}

impl Nearly {
    /// Do not go on.
    pub async fn stop(self) {
        self.added.session.close().await;
        give_up(&self.session).await;
    }
}

/// Why the last step did not work.
#[derive(Debug)]
pub struct Unfinished {
    pub error: JoinError,
    /// Whether the device may be a member all the same.
    pub may_belong: bool,
}

/// What a device says when it is told that it is a member now.
enum Completed {
    Yes,
    /// It is not, for the reason with this number.
    No(u8, JoinError),
    /// It has said nothing.
    Unknown,
}

/// The reason of a device that nobody is adding (`NoFailSafe`, 11.10.5.1).
const NOTHING_BEGUN: u8 = 3;

/// Why a device does not go on with being added (`CommissioningErrorEnum`,
/// 11.10.5.1). The last ones came with Matter 1.4.
fn for_reason(code: u8) -> JoinError {
    match code {
        // Nobody has agreed to its terms, or nobody has told it, or they have
        // changed.
        5..=7 => JoinError::WantsConsent,
        code => JoinError::Refused(format!("reason {code}")),
    }
}

async fn complete(session: &Session) -> Completed {
    let done = session.invoke(command(GENERAL_COMMISSIONING, 4), nothing());
    match timeout(LAST_ANSWER, done).await {
        Ok(Ok(answer)) => {
            let answer = answer.unwrap_or_else(nothing);
            match answer.get(0).and_then(Value::number::<u8>).unwrap_or(0) {
                0 => Completed::Yes,
                code => Completed::No(code, for_reason(code)),
            }
        }
        Ok(Err(error @ MatterError::Status { .. })) => Completed::No(0, refused(&error)),
        Ok(Err(_)) | Err(_) => Completed::Unknown,
    }
}

/// Have the device that was opened with its code wait again as before, at once
/// and not only when its time is over. Returns whether it has heard that. If
/// not, that comes by itself.
async fn give_up(session: &Session) -> bool {
    let fields = Value::structure([(0, Some(Value::from(0_u16))), (1, Some(Value::from(0_u64)))]);
    let given_up = session.invoke(command(GENERAL_COMMISSIONING, 0), fields);
    let has_heard = matches!(timeout(LAST_ANSWER, given_up).await, Ok(Ok(_)));
    session.close().await;
    has_heard
}

/// The name of a device that is being added. It is kept only if it gets there.
struct Kept<'a> {
    network: &'a Network,
    instance: Option<&'a str>,
}

impl Drop for Kept<'_> {
    fn drop(&mut self) {
        if let Some(instance) = self.instance {
            self.network.let_go(instance);
        }
    }
}

impl Hub {
    /// Add the device `code` belongs to. What the device begins from then on
    /// goes to `calls`.
    ///
    /// # Errors
    /// It was not added. It is as it was, unless it is
    /// [`JoinError::Unsure`].
    pub async fn add(
        &self,
        code: &SetupCode,
        calls: mpsc::Sender<Exchange>,
    ) -> Result<Added, JoinError> {
        let session = self.open(code).await?;
        let nearly = self.prepare(session, calls).await?;
        let finished = self.finish(nearly).await;
        finished.map_err(|unfinished| unfinished.error)
    }

    /// Do everything that makes the device in `session` a member of the home
    /// but the last step. Whoever wants to remember it does so before that.
    ///
    /// # Errors
    /// It is as it was.
    pub async fn prepare(
        &self,
        session: Session,
        calls: mpsc::Sender<Exchange>,
    ) -> Result<Nearly, JoinError> {
        // After this time the device does not wait any more either.
        let limit = Duration::from_secs(FAIL_SAFE.into());
        let joining = timeout(limit, self.join(&session, calls.clone())).await;
        match joining.unwrap_or(Err(JoinError::Lost)) {
            Ok(added) => Ok(Nearly {
                session,
                added,
                calls,
            }),
            Err(error) => {
                give_up(&session).await;
                Err(error)
            }
        }
    }

    /// The last step: from then on the device belongs to the home for good.
    ///
    /// # Errors
    /// It does not, or nobody knows.
    pub async fn finish(&self, nearly: Nearly) -> Result<Added, Unfinished> {
        let Nearly {
            session,
            mut added,
            calls,
        } = nearly;
        let mut last = complete(&added.session).await;
        let was_lost = matches!(last, Completed::Unknown);
        if was_lost {
            // Its answer may be lost. Only a member lets us in.
            added.session.close().await;
            if let Ok(met) = self.meet(&session, added.node, calls).await {
                (added.session, added.resumption, added.address) = met;
                last = match complete(&added.session).await {
                    // There is nothing left to do.
                    Completed::No(NOTHING_BEGUN, _) => Completed::Yes,
                    last => last,
                };
            }
        }
        let error = match last {
            Completed::Yes => {
                session.close().await;
                return Ok(added);
            }
            Completed::No(_, error) => Some(error),
            Completed::Unknown => None,
        };
        added.session.close().await;
        // The way it was opened with the code is open only for one that is no
        // member yet.
        let has_given_up = give_up(&session).await;
        // Only the first answer says that it is none. Whatever comes after a
        // lost one, it may have done what it was told.
        let may_belong = was_lost && !has_given_up;
        Err(Unfinished {
            may_belong,
            error: if may_belong {
                JoinError::Unsure
            } else {
                error.unwrap_or(JoinError::Lost)
            },
        })
    }

    /// A session with the device `code` belongs to.
    ///
    /// # Errors
    /// It is not there, or has another code.
    pub async fn open(&self, code: &SetupCode) -> Result<Session, JoinError> {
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
        let instance = self.authority.instance(node);
        let instance = instance.map_err(|error| refused(&error))?;
        // It says that it is there as soon as it can.
        self.network.keep(&instance);
        let mut kept = Kept {
            network: &self.network,
            instance: Some(&instance),
        };
        self.certify(session, node, &key).await?;
        let (member, resumption, address) = self.meet(session, node, calls).await?;
        kept.instance = None;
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
