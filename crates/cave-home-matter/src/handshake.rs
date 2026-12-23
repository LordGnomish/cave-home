// SPDX-License-Identifier: Apache-2.0
//! Making a session with a device: the steps of [`crate::pase`] and
//! [`crate::case`], each sent and waited for.

use crate::case::{Established, Initiator, Resumption};
use crate::client::PATIENCE;
use crate::error::{MatterError, Result};
use crate::identity::Membership;
use crate::link::{Exchange, Link, NewSession, SECURE_CHANNEL, STATUS_REPORT, Session};
use crate::message::Payload;
use crate::pase::Commissioner;
use crate::session::Timing;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// The kinds of messages (4.11.1).
pub mod opcode {
    pub const PBKDF_PARAM_REQUEST: u8 = 0x20;
    pub const PBKDF_PARAM_RESPONSE: u8 = 0x21;
    pub const PAKE1: u8 = 0x22;
    pub const PAKE2: u8 = 0x23;
    pub const PAKE3: u8 = 0x24;
    pub const SIGMA1: u8 = 0x30;
    pub const SIGMA2: u8 = 0x31;
    pub const SIGMA3: u8 = 0x32;
    pub const SIGMA2_RESUME: u8 = 0x33;
}

/// The status report of a session that is there (4.11.1.3).
pub const ESTABLISHED: [u8; 8] = [0; 8];

/// How long a device has to say how its passcode is made into a key.
const FIRST_ANSWER: Duration = Duration::from_secs(10);

/// How long making a session takes at most, whoever is called. Everybody can
/// say that he is a device.
const LIMIT: Duration = Duration::from_secs(20);

/// The body of `message`, which is to be of the kind `expected`.
fn body(message: Payload, expected: u8) -> Result<Vec<u8>> {
    if message.protocol == SECURE_CHANNEL && message.opcode == expected {
        return Ok(message.body);
    }
    Err(refused(&message))
}

/// Why there is no session, if the device has said so.
fn refused(message: &Payload) -> MatterError {
    let is_status = message.protocol == SECURE_CHANNEL && message.opcode == STATUS_REPORT;
    let code = message.body.get(6..8).filter(|_| is_status);
    MatterError::Handshake(match code {
        Some([1, 0]) => "the device does not belong to this home any more".into(),
        Some([2, 0]) => "the device has another code".into(),
        Some([4, 0]) => "the device is busy".into(),
        _ => "the device has answered something else".into(),
    })
}

/// Tell the device that what it has said does not fit, so that it need not wait
/// for more (`INVALID_PARAMETER`, 4.11.1.3).
async fn give_up(exchange: &Exchange) {
    let why = vec![1, 0, 0, 0, 0, 0, 2, 0];
    // Without this it stops by itself after a while.
    let _ = exchange.send(SECURE_CHANNEL, STATUS_REPORT, why).await;
}

/// Wait until the device says that the session is there.
async fn is_established(exchange: &mut Exchange) -> Result<()> {
    let message = exchange.receive(PATIENCE).await?;
    if message.opcode == STATUS_REPORT && message.body.get(..8) == Some(&ESTABLISHED) {
        Ok(())
    } else {
        Err(refused(&message))
    }
}

/// A session with the device at `address`, which waits for somebody who knows
/// its passcode.
///
/// # Errors
/// It is not there, or has another passcode.
pub async fn with_passcode(
    link: &Link,
    address: SocketAddr,
    timing: Timing,
    passcode: u32,
) -> Result<Session> {
    let session = agree(link, address, timing, passcode);
    timeout(LIMIT, session)
        .await
        .unwrap_or(Err(MatterError::Timeout))
}

async fn agree(link: &Link, address: SocketAddr, timing: Timing, passcode: u32) -> Result<Session> {
    let reserved = link.reserve()?;
    let mut exchange = link.call(address, timing);
    let (hub, request) = Commissioner::begin(passcode, reserved.id());
    exchange
        .send(SECURE_CHANNEL, opcode::PBKDF_PARAM_REQUEST, request)
        .await?;
    // There is nothing to compute for this answer yet.
    let response = exchange.receive(FIRST_ANSWER).await?;
    let response = body(response, opcode::PBKDF_PARAM_RESPONSE)?;
    // It counts to a hundred thousand if the device wants that.
    let agreed = tokio::task::spawn_blocking(move || hub.on_response(&response)).await;
    let (hub, pake1) = agreed.map_err(|error| MatterError::Internal(error.to_string()))??;
    exchange.send(SECURE_CHANNEL, opcode::PAKE1, pake1).await?;
    let pake2 = body(exchange.receive(PATIENCE).await?, opcode::PAKE2)?;
    let (established, pake3) = match hub.on_pake2(&pake2) {
        Ok(agreed) => agreed,
        Err(error) => {
            give_up(&exchange).await;
            return Err(error);
        }
    };
    exchange.send(SECURE_CHANNEL, opcode::PAKE3, pake3).await?;
    is_established(&mut exchange).await?;
    Ok(reserved.begin(NewSession {
        keys: established.keys,
        is_initiator: true,
        peer_session: established.peer_session,
        own_node: 0,
        peer_node: 0,
        address: exchange.address().unwrap_or(address),
        timing: established.timing.unwrap_or(timing),
    }))
}

/// A session with the member `node` of the home of `us`.
///
/// It goes on from the one that is `known` if the device remembers it as well.
/// What the device begins in it goes to `calls`. Returns what to remember for
/// the next time.
///
/// # Errors
/// The device is not there, or is another one.
pub async fn with_member(
    link: &Link,
    way: (SocketAddr, Timing),
    us: &Membership,
    node: u64,
    known: Option<&Resumption>,
    calls: mpsc::Sender<Exchange>,
) -> Result<(Session, Resumption)> {
    let session = meet(link, way, us, node, known, calls);
    timeout(LIMIT, session)
        .await
        .unwrap_or(Err(MatterError::Timeout))
}

async fn meet(
    link: &Link,
    (address, timing): (SocketAddr, Timing),
    us: &Membership,
    node: u64,
    known: Option<&Resumption>,
    calls: mpsc::Sender<Exchange>,
) -> Result<(Session, Resumption)> {
    let reserved = link.reserve()?;
    let mut exchange = link.call(address, timing);
    let (hub, sigma1) = Initiator::begin(us, node, reserved.id(), known)?;
    exchange
        .send(SECURE_CHANNEL, opcode::SIGMA1, sigma1)
        .await?;
    let answer = exchange.receive(PATIENCE).await?;
    let new = |established: &Established, address| NewSession {
        keys: established.keys.clone(),
        is_initiator: true,
        peer_session: established.peer_session,
        own_node: us.node(),
        peer_node: node,
        address,
        timing: established.timing.unwrap_or(timing),
    };
    if answer.opcode == opcode::SIGMA2_RESUME {
        let established = hub.on_sigma2_resume(&body(answer, opcode::SIGMA2_RESUME)?)?;
        // The session is there before the device is told: it may begin with a
        // report at once.
        let address = exchange.address().unwrap_or(address);
        let session = reserved.begin_with(new(&established, address), calls);
        let unfinished = session.clone().unless_kept();
        exchange
            .send(SECURE_CHANNEL, STATUS_REPORT, ESTABLISHED.to_vec())
            .await?;
        unfinished.keep();
        return Ok((session, established.resumption));
    }
    let sigma2 = body(answer, opcode::SIGMA2)?;
    let (established, sigma3) = match hub.on_sigma2(us, &sigma2) {
        Ok(agreed) => agreed,
        Err(error) => {
            give_up(&exchange).await;
            return Err(error);
        }
    };
    exchange
        .send(SECURE_CHANNEL, opcode::SIGMA3, sigma3)
        .await?;
    is_established(&mut exchange).await?;
    let address = exchange.address().unwrap_or(address);
    let session = reserved.begin_with(new(&established, address), calls);
    Ok((session, established.resumption))
}
