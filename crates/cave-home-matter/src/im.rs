// SPDX-License-Identifier: Apache-2.0
//! What is asked of a device and what it answers: the messages of the
//! interaction model (Matter core specification, chapter 8, and 10.6 and 10.7
//! for their form).
//!
//! A device has endpoints, one for each thing it does. An endpoint has
//! clusters, `OnOff` say, and a cluster has attributes that can be read, events
//! that have happened, and commands. Everything has a number.

use crate::error::{MatterError, Result};
use crate::tlv::{Tag, Value};

/// The number of this protocol.
pub const INTERACTION: u16 = 1;

/// The kinds of messages (10.2.1).
pub mod opcode {
    pub const STATUS_RESPONSE: u8 = 1;
    pub const READ_REQUEST: u8 = 2;
    pub const SUBSCRIBE_REQUEST: u8 = 3;
    pub const SUBSCRIBE_RESPONSE: u8 = 4;
    pub const REPORT_DATA: u8 = 5;
    pub const WRITE_REQUEST: u8 = 6;
    pub const WRITE_RESPONSE: u8 = 7;
    pub const INVOKE_REQUEST: u8 = 8;
    pub const INVOKE_RESPONSE: u8 = 9;
    pub const TIMED_REQUEST: u8 = 10;
}

/// Everything went well (8.10).
pub const SUCCESS: u8 = 0;
/// The subscription is not known here.
pub const INVALID_SUBSCRIPTION: u8 = 0x7D;

/// The version of these messages. Devices that know an older or a newer one
/// understand them: what is new in this one is nothing we say.
const REVISION: (u8, Option<Value>) = (0xFF, Some(Value::Unsigned(12)));

/// One attribute of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Attribute {
    pub endpoint: u16,
    pub cluster: u32,
    pub attribute: u32,
}

/// Attributes that are asked for. `None` is all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttributePath {
    pub endpoint: Option<u16>,
    pub cluster: Option<u32>,
    pub attribute: Option<u32>,
}

/// Events that are asked for. `None` is all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventPath {
    pub endpoint: Option<u16>,
    pub cluster: Option<u32>,
}

/// One command of a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub endpoint: u16,
    pub cluster: u32,
    pub command: u32,
}

impl From<Attribute> for AttributePath {
    fn from(one: Attribute) -> Self {
        Self {
            endpoint: Some(one.endpoint),
            cluster: Some(one.cluster),
            attribute: Some(one.attribute),
        }
    }
}

impl AttributePath {
    /// Everything a device has.
    pub const ALL: Self = Self {
        endpoint: None,
        cluster: None,
        attribute: None,
    };

    fn to_value(self) -> Value {
        Value::list([
            (2, self.endpoint.map(Value::from)),
            (3, self.cluster.map(Value::from)),
            (4, self.attribute.map(Value::from)),
        ])
    }
}

impl EventPath {
    fn to_value(self) -> Value {
        Value::list([
            (1, self.endpoint.map(Value::from)),
            (2, self.cluster.map(Value::from)),
            // It is told at once and not with the next report.
            (4, Some(Value::Bool(true))),
        ])
    }
}

/// How a device keeps us up to date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscribeRequest {
    /// How many seconds there are between two reports, at least.
    pub soonest: u16,
    /// And at most: a device without news says that.
    pub latest: u16,
    pub attributes: Vec<AttributePath>,
    pub events: Vec<EventPath>,
    /// The number of the first event we have not heard of yet.
    pub first_event: Option<u64>,
}

/// What a device says about one attribute.
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeReport {
    pub at: Attribute,
    /// Whether this is one more thing for the list that has been reported
    /// before, and not all of it.
    pub is_added: bool,
    /// The value, or the status that says why there is none.
    pub value: std::result::Result<Value, u8>,
}

/// Something that has happened at a device.
#[derive(Debug, Clone, PartialEq)]
pub struct EventReport {
    pub endpoint: u16,
    pub cluster: u32,
    pub event: u32,
    /// They are counted, also when the device starts again.
    pub number: u64,
    pub data: Value,
}

/// A message with values of a device.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    pub subscription: Option<u32>,
    pub attributes: Vec<AttributeReport>,
    pub events: Vec<EventReport>,
    /// The rest comes in the next message.
    pub has_more: bool,
    /// The device waits to hear that it has arrived.
    pub wants_answer: bool,
}

fn nonsense() -> MatterError {
    MatterError::Transport("the answer makes no sense".into())
}

fn read(body: &[u8]) -> Result<Value> {
    Value::from_bytes(body).map_err(|_| nonsense())
}

fn message(fields: impl IntoIterator<Item = (u8, Option<Value>)>) -> Vec<u8> {
    Value::structure(fields.into_iter().chain([REVISION])).to_bytes()
}

/// `values` as a list without names, `None` if there are none.
fn array<T>(values: &[T], to_value: impl Fn(&T) -> Value) -> Option<Value> {
    (!values.is_empty()).then(|| Value::Array(values.iter().map(to_value).collect()))
}

/// Ask for attributes.
#[must_use]
pub fn read_request(paths: &[AttributePath]) -> Vec<u8> {
    message([
        (0, array(paths, |path| path.to_value())),
        // What a device keeps for other homes is for those.
        (3, Some(Value::Bool(true))),
    ])
}

/// Ask to be kept up to date.
#[must_use]
pub fn subscribe_request(request: &SubscribeRequest) -> Vec<u8> {
    let filter = |number| Value::structure([(1, Some(Value::from(number)))]);
    message([
        // The device forgets the other subscriptions we had.
        (0, Some(Value::Bool(false))),
        (1, Some(Value::from(request.soonest))),
        (2, Some(Value::from(request.latest))),
        (3, array(&request.attributes, |path| path.to_value())),
        (4, array(&request.events, |path| path.to_value())),
        (
            5,
            request
                .first_event
                .map(|number| Value::Array(vec![filter(number)])),
        ),
        (7, Some(Value::Bool(true))),
    ])
}

/// The number of a new subscription, and how many seconds there are between two
/// reports at most.
///
/// # Errors
/// It is something else.
pub fn subscribe_response(body: &[u8]) -> Result<(u32, u16)> {
    let value = read(body)?;
    let id = value.get(0).and_then(Value::number);
    let latest = value.get(2).and_then(Value::number);
    id.zip(latest).ok_or_else(nonsense)
}

/// Give an attribute another value. `is_timed`: a [`timed_request`] was before
/// it.
#[must_use]
pub fn write_request(at: Attribute, value: Value, is_timed: bool) -> Vec<u8> {
    let change = Value::structure([
        (1, Some(AttributePath::from(at).to_value())),
        (2, Some(value)),
    ]);
    message([
        (0, Some(Value::Bool(false))),
        (1, Some(Value::Bool(is_timed))),
        (2, Some(Value::Array(vec![change]))),
        (3, Some(Value::Bool(false))),
    ])
}

/// Whether a change was made.
///
/// # Errors
/// It was not.
pub fn write_response(body: &[u8]) -> Result<()> {
    let value = read(body)?;
    let changes = value.get(0).and_then(Value::items).ok_or_else(nonsense)?;
    for change in changes {
        check_status(change.get(1).ok_or_else(nonsense)?)?;
    }
    Ok(())
}

/// Have a device do something. `is_timed`: a [`timed_request`] was before it.
#[must_use]
pub fn invoke_request(command: Command, fields: Value, is_timed: bool) -> Vec<u8> {
    let path = Value::list([
        (0, Some(Value::from(command.endpoint))),
        (1, Some(Value::from(command.cluster))),
        (2, Some(Value::from(command.command))),
    ]);
    let command = Value::structure([(0, Some(path)), (1, Some(fields))]);
    message([
        (0, Some(Value::Bool(false))),
        (1, Some(Value::Bool(is_timed))),
        (2, Some(Value::Array(vec![command]))),
    ])
}

/// What a device answers to a command, `None` if there is nothing to say but
/// that it was done.
///
/// # Errors
/// It was not done.
pub fn command_response(body: &[u8]) -> Result<Option<Value>> {
    let value = read(body)?;
    let answers = value.get(1).and_then(Value::items).ok_or_else(nonsense)?;
    let [answer] = answers else {
        return Err(nonsense());
    };
    if let Some(data) = answer.get(0) {
        let fields = data.get(1).cloned();
        return Ok(Some(fields.unwrap_or_else(|| Value::Struct(Vec::new()))));
    }
    let status = answer.get(1).and_then(|status| status.get(1));
    check_status(status.ok_or_else(nonsense)?)?;
    Ok(None)
}

/// Something that only counts if it follows within `within` thousandths of a
/// second: so nobody can hold back the command that opens a door.
#[must_use]
pub fn timed_request(within: u16) -> Vec<u8> {
    message([(0, Some(Value::from(within)))])
}

/// Say how it went.
#[must_use]
pub fn status_response(status: u8) -> Vec<u8> {
    message([(0, Some(Value::from(status)))])
}

/// How the other side says it went.
///
/// # Errors
/// It is something else.
pub fn status_of(body: &[u8]) -> Result<u8> {
    let status = read(body)?.get(0).and_then(Value::number);
    status.ok_or_else(nonsense)
}

fn check_status(status: &Value) -> Result<()> {
    let own = status.get(1).and_then(Value::number);
    match status.get(0).and_then(Value::number) {
        Some(SUCCESS) => Ok(()),
        Some(status) => Err(MatterError::Status { status, own }),
        None => Err(nonsense()),
    }
}

impl Report {
    /// # Errors
    /// `body` is no report.
    pub fn from_bytes(body: &[u8]) -> Result<Self> {
        let value = read(body)?;
        if !matches!(value, Value::Struct(_)) {
            return Err(nonsense());
        }
        let items = |name| value.get(name).and_then(Value::items).unwrap_or_default();
        let is_set = |name| value.get(name).and_then(Value::truth) == Some(true);
        let attributes = items(1).iter().map(AttributeReport::from_value);
        // An event that cannot be read has a status in its place, which is of
        // no use to anybody.
        let events = items(2).iter().filter_map(|event| event.get(1));
        Ok(Self {
            subscription: value.get(0).and_then(Value::number),
            attributes: attributes.collect::<Option<_>>().ok_or_else(nonsense)?,
            events: events
                .map(EventReport::from_value)
                .collect::<Option<_>>()
                .ok_or_else(nonsense)?,
            has_more: is_set(3),
            wants_answer: !is_set(4),
        })
    }
}

impl AttributeReport {
    fn from_value(value: &Value) -> Option<Self> {
        let (path, value) = if let Some(data) = value.get(1) {
            (data.get(1)?, Ok(data.get(2)?.clone()))
        } else {
            let status = value.get(0)?;
            (status.get(0)?, Err(status.get(1)?.get(0)?.number()?))
        };
        Some(Self {
            at: Attribute {
                endpoint: path.get(2)?.number()?,
                cluster: path.get(3)?.number()?,
                attribute: path.get(4)?.number()?,
            },
            is_added: path.get(5) == Some(&Value::Null),
            value,
        })
    }
}

impl EventReport {
    fn from_value(data: &Value) -> Option<Self> {
        let path = data.get(0)?;
        Some(Self {
            endpoint: path.get(1)?.number()?,
            cluster: path.get(2)?.number()?,
            event: path.get(3)?.number()?,
            number: data.get(1)?.number()?,
            data: data.get(7).cloned().unwrap_or(Value::Null),
        })
    }
}

/// The fields of a command without any.
#[must_use]
pub const fn nothing() -> Value {
    Value::Struct(Vec::<(Tag, Value)>::new())
}
