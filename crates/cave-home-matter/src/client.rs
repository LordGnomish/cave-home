// SPDX-License-Identifier: Apache-2.0
//! Asking a device for something, and waiting until it has answered.

use crate::error::{MatterError, Result};
use crate::im::{
    Attribute, AttributePath, Command, INTERACTION, INVALID_SUBSCRIPTION, Report, SUCCESS,
    SubscribeRequest, command_response, invoke_request, opcode, read_request, status_of,
    status_response, subscribe_request, subscribe_response, timed_request, write_request,
    write_response,
};
use crate::link::{Exchange, Session};
use crate::message::Payload;
use crate::tlv::Value;
use std::time::Duration;
use tokio::time::timeout;

/// How long a device has for an answer. The slowest ones compute with
/// certificates in the meantime.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// How long a device waits for the second half of something that only counts if
/// it comes at once.
const AT_ONCE: u16 = 10_000;

/// The most messages an answer may have. A bridge with 100 lamps has about as
/// many.
const LONGEST_ANSWER: usize = 1000;

/// A device that keeps us up to date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subscription {
    pub id: u32,
    /// How long it may be silent.
    pub latest: Duration,
}

/// The body of `message`, which is to be of the kind `expected`.
fn body(message: Payload, expected: u8) -> Result<Vec<u8>> {
    if message.protocol != INTERACTION {
        return Err(MatterError::Transport("another protocol".into()));
    }
    if message.opcode == expected {
        return Ok(message.body);
    }
    if message.opcode == opcode::STATUS_RESPONSE {
        let status = status_of(&message.body)?;
        return Err(MatterError::Status { status, own: None });
    }
    Err(MatterError::Transport("another answer".into()))
}

/// Say something in `exchange`. A device that sleeps asks for long pauses, up to
/// an hour, and nobody waits for that.
async fn send(exchange: &Exchange, opcode: u8, body: Vec<u8>) -> Result<()> {
    let sending = exchange.send(INTERACTION, opcode, body);
    let sent = timeout(PATIENCE, sending).await;
    sent.unwrap_or(Err(MatterError::Timeout))
}

/// Take in the reports that come one behind the other, up to the last one.
///
/// # Errors
/// They stop before that.
pub async fn receive_report(exchange: &mut Exchange) -> Result<Report> {
    let mut all = Report::default();
    for _ in 0..LONGEST_ANSWER {
        let message = exchange.receive(PATIENCE).await?;
        let part = Report::from_bytes(&body(message, opcode::REPORT_DATA)?)?;
        all.subscription = part.subscription.or(all.subscription);
        all.attributes.extend(part.attributes);
        all.events.extend(part.events);
        if !part.has_more {
            all.wants_answer = part.wants_answer;
            return Ok(all);
        }
        answer(exchange, SUCCESS).await?;
    }
    Err(MatterError::Transport("the answer has no end".into()))
}

/// Say how it went.
///
/// # Errors
/// The other side does not hear it.
pub async fn answer(exchange: &Exchange, status: u8) -> Result<()> {
    let body = status_response(status);
    send(exchange, opcode::STATUS_RESPONSE, body).await
}

/// Say that nobody here knows the subscription somebody reports for. The device
/// ends it then.
///
/// # Errors
/// The other side does not hear it.
pub async fn refuse(exchange: &Exchange) -> Result<()> {
    answer(exchange, INVALID_SUBSCRIPTION).await
}

impl Session {
    /// Ask for attributes.
    ///
    /// # Errors
    /// The device does not answer.
    pub async fn read(&self, paths: &[AttributePath]) -> Result<Report> {
        let mut exchange = self.exchange()?;
        let request = read_request(paths);
        send(&exchange, opcode::READ_REQUEST, request).await?;
        let report = receive_report(&mut exchange).await?;
        if report.wants_answer {
            answer(&exchange, SUCCESS).await?;
        }
        Ok(report)
    }

    /// Ask for one attribute.
    ///
    /// # Errors
    /// The device does not answer, or does not have it.
    pub async fn read_one(&self, at: Attribute) -> Result<Value> {
        let mut report = self.read(&[at.into()]).await?;
        let mut whole = None;
        for part in report.attributes.drain(..) {
            let value = part
                .value
                .map_err(|status| MatterError::Status { status, own: None })?;
            match &mut whole {
                Some(Value::Array(items)) if part.is_added => items.push(value),
                _ => whole = Some(value),
            }
        }
        whole.ok_or_else(|| MatterError::NotFound("the attribute".into()))
    }

    /// Say that something follows that only counts if it comes at once.
    async fn announce(&self, exchange: &mut Exchange) -> Result<()> {
        let request = timed_request(AT_ONCE);
        send(exchange, opcode::TIMED_REQUEST, request).await?;
        let message = exchange.receive(PATIENCE).await?;
        match status_of(&body(message, opcode::STATUS_RESPONSE)?)? {
            SUCCESS => Ok(()),
            status => Err(MatterError::Status { status, own: None }),
        }
    }

    /// Give an attribute another value.
    ///
    /// # Errors
    /// The device does not answer, or does not want it.
    pub async fn write(&self, at: Attribute, value: Value) -> Result<()> {
        let mut exchange = self.exchange()?;
        let request = write_request(at, value, false);
        send(&exchange, opcode::WRITE_REQUEST, request).await?;
        let message = exchange.receive(PATIENCE).await?;
        write_response(&body(message, opcode::WRITE_RESPONSE)?)
    }

    /// Have the device do something. Returns what it answers, `None` if that
    /// is only that it was done.
    ///
    /// # Errors
    /// The device does not answer, or does not do it.
    pub async fn invoke(&self, command: Command, fields: Value) -> Result<Option<Value>> {
        self.ask(command, fields, false).await
    }

    /// [`invoke`](Self::invoke) for what may not be held back on the way, like
    /// the command that opens a door.
    ///
    /// # Errors
    /// The device does not answer, or does not do it.
    pub async fn invoke_timed(&self, command: Command, fields: Value) -> Result<Option<Value>> {
        self.ask(command, fields, true).await
    }

    async fn ask(&self, command: Command, fields: Value, is_timed: bool) -> Result<Option<Value>> {
        let mut exchange = self.exchange()?;
        if is_timed {
            self.announce(&mut exchange).await?;
        }
        let request = invoke_request(command, fields, is_timed);
        send(&exchange, opcode::INVOKE_REQUEST, request).await?;
        let message = exchange.receive(PATIENCE).await?;
        command_response(&body(message, opcode::INVOKE_RESPONSE)?)
    }

    /// Have the device keep us up to date. Returns how everything is now. What
    /// changes comes in conversations the device begins.
    ///
    /// # Errors
    /// The device does not answer, or has no room for another subscription.
    pub async fn subscribe(&self, request: &SubscribeRequest) -> Result<(Subscription, Report)> {
        let mut exchange = self.exchange()?;
        let request = subscribe_request(request);
        send(&exchange, opcode::SUBSCRIBE_REQUEST, request).await?;
        let report = receive_report(&mut exchange).await?;
        answer(&exchange, SUCCESS).await?;
        let message = exchange.receive(PATIENCE).await?;
        let (id, latest) = subscribe_response(&body(message, opcode::SUBSCRIBE_RESPONSE)?)?;
        let latest = Duration::from_secs(u64::from(latest));
        Ok((Subscription { id, latest }, report))
    }
}
